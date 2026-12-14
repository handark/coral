//! GPUI window for the spike: a vertical-tab sidebar with Coral tokens, the
//! terminal grid, and a status bar with live metrics.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use coral_theme::{CORAL_DARK, Rgb};
use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::{
    App, Bounds, Context, FocusHandle, Font, FontStyle, FontWeight, Hsla, KeyDownEvent, Pixels,
    Rgba, ScrollEvent, SharedString, TextAlign, TextRun, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, canvas, div, fill, point, prelude::*,
    px, size,
};

use crate::grid::{CursorShape, GridSnapshot, VtBackend};
use crate::keys;
use crate::session::Session;

const FONT_SIZE: f32 = 13.0;
const LINE_HEIGHT: f32 = 1.3;
const SIDEBAR_WIDTH: f32 = 220.0;
const PADDING: f32 = 12.0;

fn rgb(c: Rgb) -> Rgba {
    gpui::rgb(c.to_hex())
}

fn rgba(c: Rgb, alpha: f32) -> Rgba {
    let mut out = gpui::rgb(c.to_hex());
    out.a = alpha;
    out
}

fn hsla(c: Rgb) -> Hsla {
    rgb(c).into()
}

fn mono_family() -> SharedString {
    std::env::var("CORAL_FONT")
        .unwrap_or_else(|_| "Menlo".into())
        .into()
}

fn opacity() -> f32 {
    std::env::var("CORAL_OPACITY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.94_f32)
        .clamp(0.3, 1.0)
}

/// Rolling performance samples shown in the status bar.
#[derive(Default)]
struct Metrics {
    key_at: Option<Instant>,
    latencies_ms: VecDeque<f64>,
    paint_ms: VecDeque<f64>,
    frames: VecDeque<Instant>,
}

impl Metrics {
    fn push(buf: &mut VecDeque<f64>, v: f64) {
        if buf.len() == 240 {
            buf.pop_front();
        }
        buf.push_back(v);
    }

    fn percentile(buf: &VecDeque<f64>, p: f64) -> Option<f64> {
        if buf.is_empty() {
            return None;
        }
        let mut v: Vec<f64> = buf.iter().copied().collect();
        v.sort_by(f64::total_cmp);
        Some(v[((v.len() - 1) as f64 * p).round() as usize])
    }

    fn fps(&mut self) -> usize {
        let cutoff = Instant::now() - Duration::from_secs(1);
        while self.frames.front().is_some_and(|t| *t < cutoff) {
            self.frames.pop_front();
        }
        self.frames.len()
    }
}

pub struct TerminalSpike<B: VtBackend> {
    session: Rc<Session>,
    snapshot: Option<Rc<GridSnapshot>>,
    focus: FocusHandle,
    metrics: Rc<RefCell<Metrics>>,
    grid_size: Rc<RefCell<(u16, u16)>>,
    scroll_accum: f32,
    _frames: gpui::Task<()>,
    _backend: std::marker::PhantomData<B>,
}

impl<B: VtBackend> TerminalSpike<B> {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = unbounded::<()>();
        let pending = Arc::new(AtomicBool::new(false));
        let pending_vt = pending.clone();
        let session = Session::spawn::<B>(100, 30, move || {
            // Coalesce: one wake-up in flight at a time.
            if !pending_vt.swap(true, Ordering::AcqRel) {
                let _ = tx.unbounded_send(());
            }
        })
        .expect("failed to start the shell");

        let frames = cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                pending.store(false, Ordering::Release);
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });

        let focus = cx.focus_handle();
        focus.focus(window, cx);

        Self {
            session: Rc::new(session),
            snapshot: None,
            focus,
            metrics: Rc::default(),
            grid_size: Rc::new(RefCell::new((100, 30))),
            scroll_accum: 0.0,
            _frames: frames,
            _backend: std::marker::PhantomData,
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        if m.platform {
            match ks.key.as_str() {
                "q" => cx.quit(),
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        self.session.write(b"\x1b[200~");
                        self.session.write(text.as_bytes());
                        self.session.write(b"\x1b[201~");
                    }
                }
                _ => {}
            }
            return;
        }
        let app_cursor = self.snapshot.as_ref().is_some_and(|s| s.app_cursor);
        if let Some(bytes) = keys::encode(
            &ks.key,
            ks.key_char.as_deref(),
            m.control,
            m.alt,
            m.shift,
            app_cursor,
        ) {
            self.metrics.borrow_mut().key_at = Some(Instant::now());
            self.session.write(&bytes);
            cx.stop_propagation();
        }
    }

    fn on_scroll(&mut self, ev: &ScrollEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        let line_h = FONT_SIZE * LINE_HEIGHT;
        let dy: f32 = ev.delta.pixel_delta(px(line_h)).y.into();
        self.scroll_accum += dy / line_h;
        let lines = self.scroll_accum.trunc();
        if lines != 0.0 {
            self.scroll_accum -= lines;
            // Positive dy = wheel up = towards history.
            self.session.scroll(-(lines as i32));
        }
    }

    fn sidebar(&self, title: SharedString) -> impl IntoElement {
        let ui = CORAL_DARK.ui;
        let r = CORAL_DARK.radii;
        let sp = CORAL_DARK.spacing;
        let tab = |label: SharedString, detail: SharedString, selected: bool| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .px(px(sp.sm))
                .py(px(sp.xs))
                .rounded(px(r.card))
                .border_1()
                .border_color(if selected {
                    rgb(ui.accent)
                } else {
                    rgba(ui.border_subtle, 0.0)
                })
                .bg(if selected {
                    rgb(ui.accent_bg)
                } else {
                    rgba(ui.bg_surface, 0.0)
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if selected {
                            rgb(ui.accent_fg)
                        } else {
                            rgb(ui.text_primary)
                        })
                        .child(
                            div()
                                .size(px(7.0))
                                .rounded_full()
                                .bg(rgb(ui.success_bright)),
                        )
                        .child(label),
                )
                .child(
                    div()
                        .pl(px(15.0))
                        .text_size(px(12.0))
                        .text_color(rgb(ui.text_muted))
                        .child(detail),
                )
        };
        div()
            .flex()
            .flex_col()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_none()
            .pt(px(44.0))
            .px(px(sp.xs))
            .gap(px(6.0))
            .bg(rgba(ui.bg_surface, opacity()))
            .border_r_1()
            .border_color(rgb(ui.border_subtle))
            .font_family(".SystemUIFont")
            .child(
                div()
                    .px(px(sp.sm))
                    .pb(px(6.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ui.text_muted))
                    .child("PESTAÑAS"),
            )
            .child(tab(title, format!("{} · spike", B::NAME).into(), true))
            .child(tab(
                "servidor dev".into(),
                "~/proyecto · npm run dev".into(),
                false,
            ))
    }

    fn status_bar(&self) -> impl IntoElement {
        let ui = CORAL_DARK.ui;
        let mut m = self.metrics.borrow_mut();
        let fps = m.fps();
        let lat50 = Metrics::percentile(&m.latencies_ms, 0.5);
        let lat99 = Metrics::percentile(&m.latencies_ms, 0.99);
        let paint99 = Metrics::percentile(&m.paint_ms, 0.99);
        let (cols, rows) = *self.grid_size.borrow();
        let fmt = |v: Option<f64>| v.map_or("–".to_owned(), |v| format!("{v:.1}"));
        let scrollback = self.snapshot.as_ref().map_or(0, |s| s.scrollback);
        div()
            .flex()
            .items_center()
            .gap(px(18.0))
            .h(px(26.0))
            .px(px(PADDING))
            .border_t_1()
            .border_color(rgb(ui.border_subtle))
            .bg(rgba(ui.bg_base, opacity()))
            .font_family(mono_family())
            .text_size(px(11.0))
            .text_color(rgb(ui.text_muted))
            .child(div().text_color(rgb(ui.accent)).child(B::NAME))
            .child(format!("{cols}×{rows}"))
            .child(format!("{fps} fps"))
            .child(format!(
                "tecla→frame p50 {} ms · p99 {} ms",
                fmt(lat50),
                fmt(lat99)
            ))
            .child(format!("paint p99 {} ms", fmt(paint99)))
            .child(format!("historial {scrollback}"))
    }
}

impl<B: VtBackend> Render for TerminalSpike<B> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.session.has_exited() {
            cx.quit();
        }
        if let Some(s) = self.session.take_snapshot() {
            self.snapshot = Some(Rc::new(s));
        }
        let title: SharedString = self
            .snapshot
            .as_ref()
            .and_then(|s| s.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "zsh".into())
            .into();
        window.set_window_title(&title);

        let ui = CORAL_DARK.ui;
        let snapshot = self.snapshot.clone();
        let session = self.session.clone();
        let grid_size = self.grid_size.clone();
        let metrics = self.metrics.clone();

        let grid = canvas(
            move |bounds, window, _cx| {
                let font = gpui::font(mono_family());
                let font_size = px(FONT_SIZE);
                let ts = window.text_system();
                let font_id = ts.resolve_font(&font);
                let cell_w = ts
                    .advance(font_id, font_size, 'm')
                    .map(|s| s.width)
                    .unwrap_or(px(8.0));
                let cell_h = px((FONT_SIZE * LINE_HEIGHT).round());
                let inner_w: f32 = (bounds.size.width - px(PADDING * 2.0)).into();
                let inner_h: f32 = (bounds.size.height - px(PADDING * 2.0)).into();
                let cw: f32 = cell_w.into();
                let ch: f32 = cell_h.into();
                let cols = ((inner_w / cw).floor() as u16).max(10);
                let rows = ((inner_h / ch).floor() as u16).max(3);
                if *grid_size.borrow() != (cols, rows) {
                    *grid_size.borrow_mut() = (cols, rows);
                    let scale = window.scale_factor();
                    session.resize(cols, rows, (cw * scale) as u32, (ch * scale) as u32);
                }
                (font, cell_w, cell_h)
            },
            move |bounds, (font, cell_w, cell_h), window, cx| {
                let started = Instant::now();
                let Some(snap) = snapshot else { return };
                paint_grid(&snap, bounds, &font, cell_w, cell_h, window, cx);
                let mut m = metrics.borrow_mut();
                let now = Instant::now();
                Metrics::push(&mut m.paint_ms, (now - started).as_secs_f64() * 1000.0);
                m.frames.push_back(now);
                if let Some(key_at) = m.key_at
                    && snap.fed_at > key_at
                {
                    Metrics::push(&mut m.latencies_ms, (now - key_at).as_secs_f64() * 1000.0);
                    m.key_at = None;
                }
            },
        )
        .size_full();

        div()
            .flex()
            .size_full()
            .bg(rgba(ui.bg_base, opacity()))
            .text_color(rgb(ui.text_primary))
            .child(self.sidebar(title))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        div()
                            .id("terminal")
                            .flex_1()
                            .min_h_0()
                            .mt(px(30.0))
                            .track_focus(&self.focus)
                            .on_key_down(cx.listener(Self::on_key))
                            .on_scroll(cx.listener(Self::on_scroll))
                            .child(grid),
                    )
                    .child(self.status_bar()),
            )
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_grid(
    snap: &GridSnapshot,
    bounds: Bounds<Pixels>,
    font: &Font,
    cell_w: Pixels,
    cell_h: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let term = CORAL_DARK.terminal;
    let origin = bounds.origin + point(px(PADDING), px(PADDING));
    let font_size = px(FONT_SIZE);
    let cell_origin = |x: u16, y: u16| origin + point(cell_w * f32::from(x), cell_h * f32::from(y));

    for y in 0..snap.rows {
        let row = snap.row(y);

        // Backgrounds, merged into horizontal runs.
        let mut x = 0;
        while x < snap.cols {
            let Some(bg) = row[x as usize].bg else {
                x += 1;
                continue;
            };
            let start = x;
            while x < snap.cols && row[x as usize].bg == Some(bg) {
                x += 1;
            }
            let b = Bounds::new(
                cell_origin(start, y),
                size(cell_w * f32::from(x - start), cell_h),
            );
            window.paint_quad(fill(b, rgb(bg)));
        }

        // Text, in runs of identical style. Wide glyphs are painted alone so
        // the grid stays aligned.
        let mut x = 0;
        while x < snap.cols {
            let cell = &row[x as usize];
            if cell.flags.spacer || cell.text.is_empty() || cell.text == " " {
                x += 1;
                continue;
            }
            let start = x;
            let mut text = String::new();
            if cell.flags.wide {
                text.push_str(&cell.text);
                x += 1;
            } else {
                while x < snap.cols {
                    let c = &row[x as usize];
                    if c.flags.wide || c.flags.spacer || c.fg != cell.fg || c.flags != cell.flags {
                        break;
                    }
                    text.push_str(if c.text.is_empty() { " " } else { &c.text });
                    x += 1;
                }
            }
            let mut run_font = font.clone();
            if cell.flags.bold {
                run_font.weight = FontWeight::BOLD;
            }
            if cell.flags.italic {
                run_font.style = FontStyle::Italic;
            }
            let mut color = hsla(cell.fg);
            if cell.flags.dim {
                color.a = 0.6;
            }
            let run = TextRun {
                len: text.len(),
                font: run_font,
                color,
                background_color: None,
                underline: cell.flags.underline.then(|| gpui::UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(color),
                    wavy: false,
                }),
                strikethrough: cell.flags.strikethrough.then(|| gpui::StrikethroughStyle {
                    thickness: px(1.0),
                    color: Some(color),
                }),
            };
            let force = (!cell.flags.wide).then_some(cell_w);
            let line = window
                .text_system()
                .shape_line(text.into(), font_size, &[run], force);
            let _ = line.paint(
                cell_origin(start, y),
                cell_h,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }

    // Cursor.
    if let Some((cx_, cy)) = snap.cursor
        && cx_ < snap.cols
        && cy < snap.rows
    {
        let o = cell_origin(cx_, cy);
        let accent = rgb(term.cursor);
        match snap.cursor_shape {
            CursorShape::Block => {
                window.paint_quad(fill(Bounds::new(o, size(cell_w, cell_h)), accent));
                let cell = &snap.row(cy)[cx_ as usize];
                if !cell.text.is_empty() && cell.text != " " {
                    let run = TextRun {
                        len: cell.text.len(),
                        font: font.clone(),
                        color: hsla(term.cursor_text),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = window.text_system().shape_line(
                        cell.text.clone().into(),
                        font_size,
                        &[run],
                        Some(cell_w),
                    );
                    let _ = line.paint(o, cell_h, TextAlign::Left, None, window, cx);
                }
            }
            CursorShape::Bar => {
                window.paint_quad(fill(Bounds::new(o, size(px(2.0), cell_h)), accent))
            }
            CursorShape::Underline => window.paint_quad(fill(
                Bounds::new(o + point(px(0.0), cell_h - px(2.0)), size(cell_w, px(2.0))),
                accent,
            )),
            CursorShape::HollowBlock => {
                window.paint_quad(gpui::outline(
                    Bounds::new(o, size(cell_w, cell_h)),
                    accent,
                    gpui::BorderStyle::Solid,
                ));
            }
        }
    }
}

/// Opens the spike window and runs the app until the shell exits.
pub fn run_app<B: VtBackend>() {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1100.0), px(700.0)), cx);
        let background = if opacity() < 1.0 {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        };
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(format!("Coral spike · {}", B::NAME).into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(16.0), px(16.0))),
                }),
                window_background: background,
                window_min_size: Some(size(px(480.0), px(300.0))),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| TerminalSpike::<B>::new(window, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
