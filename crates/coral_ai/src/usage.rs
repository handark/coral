//! What the AI cost this month, kept in a small JSON file so the monthly
//! limit holds across restarts.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::Provider;

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Month {
    month: String,
    usd: f64,
    calls: u64,
}

static LOCK: Mutex<()> = Mutex::new(());

fn path() -> PathBuf {
    if let Some(p) = std::env::var_os("CORAL_AI_USAGE_FILE") {
        return p.into();
    }
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Coral")
        .join("ai-usage.json")
}

/// Dollars per million tokens (input, output) for models with a known
/// price; `None` for the rest.
fn known_price(model: &str) -> Option<(f64, f64)> {
    // OpenRouter and similar prefix the vendor: «openai/gpt-6-luna».
    let m = model.rsplit('/').next().unwrap_or(model);
    let table: &[(&str, (f64, f64))] = &[
        ("claude-haiku-5", (0.10, 0.50)),
        ("claude-haiku", (1.0, 5.0)),
        ("claude-opus-5-5", (4.0, 20.0)),
        ("claude-opus", (5.0, 25.0)),
        ("claude-sonnet-5", (2.0, 10.0)),
        ("claude-sonnet", (3.0, 15.0)),
        ("claude-fable-5-2", (8.0, 40.0)),
        ("claude-fable", (10.0, 50.0)),
        ("claude-mythos", (10.0, 50.0)),
        ("gpt-6-luna", (0.10, 0.50)),
        ("gpt-5.6-luna", (0.20, 1.20)),
        ("gpt-5.4-nano", (0.20, 1.25)),
        ("gpt-5.4-mini", (0.75, 4.50)),
        ("gpt-6.1-terra", (1.0, 5.0)),
        ("gpt-5.6-terra", (2.0, 12.0)),
        ("gpt-6.2-sol", (2.0, 10.0)),
        ("gpt-6-sol", (2.0, 10.0)),
        ("gpt-5.6-sol", (5.0, 30.0)),
        ("gpt-6.3-astra", (8.0, 40.0)),
        ("gpt-6-astra", (10.0, 50.0)),
        ("gpt-5.5", (5.0, 30.0)),
        ("gpt-5.4", (2.50, 15.0)),
        ("gemini-3.1-flash-lite", (0.25, 1.50)),
        ("gemini-3.5-flash-lite", (0.30, 2.50)),
        ("gemini-3.8-flash", (1.50, 7.50)),
        ("gemini-3.6-flash", (1.50, 7.50)),
        ("gemini-4-hydrogen", (1.50, 7.50)),
        ("gemini-4-neon", (3.0, 15.0)),
        ("gemini-4-carbon", (4.0, 20.0)),
        ("gemini-3.1-pro", (2.0, 12.0)),
    ];
    // Longest matching prefix wins («gpt-6-sol» before «gpt-6»).
    table
        .iter()
        .filter(|(prefix, _)| m.starts_with(prefix))
        .max_by_key(|(prefix, _)| prefix.len())
        .map(|(_, p)| *p)
}

/// Dollars per million tokens: (input, output). Models on this Mac are
/// free; an unknown hosted model counts at a mid price so the monthly
/// limit still holds, except on compatible servers, which are often
/// local (LM Studio) and whose prices Coral can't know.
fn price(provider: Provider, model: &str) -> (f64, f64) {
    match provider {
        Provider::Ollama => (0.0, 0.0),
        Provider::Compatible => known_price(model).unwrap_or((0.0, 0.0)),
        _ => known_price(model).unwrap_or((3.0, 15.0)),
    }
}

pub fn cost(provider: Provider, model: &str, input_tokens: u64, output_tokens: u64) -> f64 {
    let (i, o) = price(provider, model);
    (input_tokens as f64 * i + output_tokens as f64 * o) / 1_000_000.0
}

/// «2026-12» for a unix time, in UTC.
pub fn month_of(unix: u64) -> String {
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = (unix / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}")
}

fn now_month() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    month_of(now)
}

fn load() -> Month {
    let m: Month = std::fs::read(path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    if m.month == now_month() {
        m
    } else {
        Month {
            month: now_month(),
            ..Month::default()
        }
    }
}

/// Dollars spent this month.
pub fn this_month() -> f64 {
    let _g = LOCK.lock();
    load().usd
}

/// Adds a request's cost; returns the month's total.
pub fn add(usd: f64) -> f64 {
    let _g = LOCK.lock();
    let mut m = load();
    m.usd += usd;
    m.calls += 1;
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec(&m) {
        let _ = std::fs::write(&p, bytes);
    }
    m.usd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_from_unix_time() {
        assert_eq!(month_of(0), "1970-01");
        assert_eq!(month_of(1_798_675_200), "2026-12"); // 2026-12-31
        assert_eq!(month_of(1_798_761_600), "2027-01");
        assert_eq!(month_of(951_782_400), "2000-02"); // leap day
    }

    #[test]
    fn haiku_is_cheap_and_unknown_is_not_free() {
        let a = Provider::Anthropic;
        assert!((cost(a, "claude-haiku-5-5", 1_000_000, 0) - 0.10).abs() < 1e-9);
        assert!((cost(a, "claude-sonnet-5-5", 0, 1_000_000) - 10.0).abs() < 1e-9);
        assert!(cost(a, "some-new-model", 1000, 1000) > 0.0);
        assert!((cost(Provider::OpenAi, "gpt-6-luna", 1_000_000, 0) - 0.10).abs() < 1e-9);
        assert!((cost(Provider::OpenAi, "gpt-6-sol", 0, 1_000_000) - 10.0).abs() < 1e-9);
        let or = cost(Provider::Compatible, "openai/gpt-6.2-sol", 1_000_000, 0);
        assert!((or - 2.0).abs() < 1e-9);
        assert_eq!(cost(Provider::Compatible, "qwen3-local", 5000, 5000), 0.0);
        assert_eq!(cost(Provider::Ollama, "gpt-6-luna", 5000, 5000), 0.0);
    }
}
