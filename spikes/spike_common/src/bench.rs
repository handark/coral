//! Headless benchmark: same workload for every backend.
//!
//! Measures parse throughput on three kinds of output, the cost of copying
//! a viewport snapshot, and peak memory with a full scrollback.

use std::time::{Duration, Instant};

use crate::grid::VtBackend;

const COLS: u16 = 200;
const ROWS: u16 = 50;
const SCROLLBACK: usize = 100_000;
const TARGET_BYTES: usize = 64 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;

/// Deterministic pseudo-random generator so every run feeds the same bytes.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
}

/// Plain ASCII log lines, like `cat` of a large file.
fn plain_text() -> Vec<u8> {
    let mut rng = Lcg(1);
    let mut out = Vec::with_capacity(TARGET_BYTES);
    let words = [
        "build",
        "compiling",
        "warning",
        "error",
        "src/main.rs",
        "ok",
        "test",
        "crate",
    ];
    while out.len() < TARGET_BYTES {
        let n = 5 + rng.next() % 20;
        for i in 0..n {
            if i > 0 {
                out.push(b' ');
            }
            out.extend_from_slice(words[(rng.next() % words.len() as u32) as usize].as_bytes());
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// Stress case: random truecolor and 256-color SGR, so almost every token
/// has a distinct style.
fn colored_text() -> Vec<u8> {
    let mut rng = Lcg(2);
    let mut out = Vec::with_capacity(TARGET_BYTES);
    while out.len() < TARGET_BYTES {
        for _ in 0..(4 + rng.next() % 8) {
            match rng.next() % 3 {
                0 => out.extend_from_slice(format!("\x1b[38;5;{}m", rng.next() % 256).as_bytes()),
                1 => out.extend_from_slice(
                    format!(
                        "\x1b[1;38;2;{};{};{}m",
                        rng.next() % 256,
                        rng.next() % 256,
                        rng.next() % 256
                    )
                    .as_bytes(),
                ),
                _ => out.extend_from_slice(b"\x1b[0m"),
            }
            out.extend_from_slice(b"token_");
            out.extend_from_slice((rng.next() % 10_000).to_string().as_bytes());
            out.push(b' ');
        }
        out.extend_from_slice(b"\x1b[0m\r\n");
    }
    out
}

/// Colored output limited to the 16 ANSI colors plus bold, like `cargo`,
/// `npm` or `git diff`. Far fewer distinct styles than [`colored_text`].
fn ansi16_text() -> Vec<u8> {
    let mut rng = Lcg(5);
    let mut out = Vec::with_capacity(TARGET_BYTES);
    while out.len() < TARGET_BYTES {
        for _ in 0..(4 + rng.next() % 8) {
            let color = 30 + rng.next() % 8;
            if rng.next().is_multiple_of(4) {
                out.extend_from_slice(format!("\x1b[1;{color}m").as_bytes());
            } else {
                out.extend_from_slice(format!("\x1b[{color}m").as_bytes());
            }
            out.extend_from_slice(b"src/module_");
            out.extend_from_slice((rng.next() % 1000).to_string().as_bytes());
            out.extend_from_slice(b".rs\x1b[0m ");
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// Unicode-heavy output: accents, CJK (wide), emoji with ZWJ sequences.
fn unicode_text() -> Vec<u8> {
    let mut rng = Lcg(3);
    let samples = [
        "añadir canción",
        "日本語のテキスト",
        "한국어",
        "👩‍💻 deploy ✅",
        "Ελληνικά",
        "ﬁ ligature ≠ →",
    ];
    let mut out = Vec::with_capacity(TARGET_BYTES);
    while out.len() < TARGET_BYTES {
        for _ in 0..(3 + rng.next() % 6) {
            out.extend_from_slice(samples[(rng.next() % samples.len() as u32) as usize].as_bytes());
            out.push(b' ');
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// Full-screen redraws with cursor addressing, like `htop` or `vim`.
fn cursor_heavy() -> Vec<u8> {
    let mut rng = Lcg(4);
    let mut out = Vec::with_capacity(TARGET_BYTES);
    while out.len() < TARGET_BYTES {
        let row = 1 + rng.next() % u32::from(ROWS);
        let col = 1 + rng.next() % u32::from(COLS - 20);
        out.extend_from_slice(
            format!(
                "\x1b[{row};{col}H\x1b[4{}m cpu {:>3}% \x1b[0m",
                rng.next() % 8,
                rng.next() % 100
            )
            .as_bytes(),
        );
        if rng.next().is_multiple_of(200) {
            out.extend_from_slice(b"\x1b[2J");
        }
    }
    out
}

fn throughput<B: VtBackend>(data: &[u8]) -> f64 {
    let mut vt = B::new(COLS, ROWS, SCROLLBACK, Box::new(|_| {}));
    // Warm-up.
    vt.feed(&data[..CHUNK.min(data.len())]);
    let start = Instant::now();
    for chunk in data.chunks(CHUNK) {
        vt.feed(chunk);
    }
    let secs = start.elapsed().as_secs_f64();
    data.len() as f64 / (1024.0 * 1024.0) / secs
}

fn snapshot_cost<B: VtBackend>(data: &[u8]) -> (f64, f64) {
    let mut vt = B::new(COLS, ROWS, SCROLLBACK, Box::new(|_| {}));
    vt.feed(&data[..(4 * 1024 * 1024).min(data.len())]);
    let mut samples: Vec<Duration> = (0..500)
        .map(|_| {
            let t = Instant::now();
            let snap = vt.snapshot();
            std::hint::black_box(&snap);
            t.elapsed()
        })
        .collect();
    samples.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    (
        ms(samples[samples.len() / 2]),
        ms(samples[samples.len() * 99 / 100]),
    )
}

/// Current physical footprint in MB, the number Activity Monitor shows.
fn footprint_mb() -> f64 {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: proc_pid_rusage writes a rusage_info_v2 into the buffer.
        unsafe {
            let mut info: libc::rusage_info_v2 = std::mem::zeroed();
            let ptr = (&raw mut info).cast::<libc::rusage_info_t>();
            if libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V2, ptr) == 0 {
                return info.ri_phys_footprint as f64 / (1024.0 * 1024.0);
            }
        }
    }
    0.0
}

/// Memory of one terminal holding a full scrollback of colored lines,
/// generated on the fly so the input does not count.
fn scrollback_memory<B: VtBackend>() -> (f64, usize) {
    let before = footprint_mb();
    let mut vt = B::new(COLS, ROWS, SCROLLBACK, Box::new(|_| {}));
    let mut rng = Lcg(6);
    let mut line = Vec::new();
    for _ in 0..(SCROLLBACK + ROWS as usize * 2) {
        line.clear();
        for _ in 0..12 {
            line.extend_from_slice(format!("\x1b[{}m", 30 + rng.next() % 8).as_bytes());
            line.extend_from_slice(b"word_");
            line.extend_from_slice((rng.next() % 10_000).to_string().as_bytes());
            line.extend_from_slice(b" ");
        }
        line.extend_from_slice(b"\x1b[0m\r\n");
        vt.feed(&line);
    }
    let rows_kept = vt.snapshot().scrollback;
    (footprint_mb() - before, rows_kept)
}

/// Runs the whole suite and prints one JSON object.
pub fn run<B: VtBackend>() {
    // Memory first, before the large inputs exist.
    let (scrollback_mb, rows_kept) = scrollback_memory::<B>();

    let results = [
        ("plain_mb_s", throughput::<B>(&plain_text())),
        ("ansi16_mb_s", throughput::<B>(&ansi16_text())),
        ("truecolor_stress_mb_s", throughput::<B>(&colored_text())),
        ("unicode_mb_s", throughput::<B>(&unicode_text())),
        ("cursor_mb_s", throughput::<B>(&cursor_heavy())),
    ];
    let (snap_p50, snap_p99) = snapshot_cost::<B>(&ansi16_text());

    let mut json = format!(
        "{{\n  \"backend\": \"{}\",\n  \"grid\": \"{COLS}x{ROWS}\",\n  \"scrollback_lines\": {SCROLLBACK},\n",
        B::NAME
    );
    for (k, v) in results {
        json.push_str(&format!("  \"{k}\": {v:.1},\n"));
    }
    json.push_str(&format!(
        "  \"snapshot_p50_ms\": {snap_p50:.3},\n  \"snapshot_p99_ms\": {snap_p99:.3},\n  \"scrollback_rows_kept\": {rows_kept},\n  \"scrollback_footprint_mb\": {scrollback_mb:.0}\n}}"
    ));
    println!("{json}");
}
