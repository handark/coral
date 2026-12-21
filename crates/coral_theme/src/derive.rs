//! UI tokens for themes that only define terminal colors (Ghostty, Warp).
//! Every text token is pushed until it meets WCAG AA on the surfaces it
//! sits on, so any imported palette gives a readable sidebar and menus.

use crate::{Radii, Rgb, TerminalColors, Theme, UiColors, contrast_ratio, relative_luminance};

/// Mixes `a` toward `b`; `t = 0` is `a`, `t = 1` is `b`.
pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Rgb::new(m(a.r, b.r), m(a.g, b.g), m(a.b, b.b))
}

/// `fg`, moved toward white or black (whichever is away from the
/// backgrounds) until it reaches `min` contrast on every one of them.
pub fn ensure(fg: Rgb, bgs: &[Rgb], min: f64) -> Rgb {
    let dark = bgs.iter().map(|b| relative_luminance(*b)).sum::<f64>() / bgs.len() as f64 <= 0.18;
    let target = if dark {
        Rgb::hex(0xffffff)
    } else {
        Rgb::hex(0x000000)
    };
    let ok = |c: Rgb| bgs.iter().all(|b| contrast_ratio(c, *b) >= min);
    let mut c = fg;
    for step in 1..=20 {
        if ok(c) {
            return c;
        }
        c = mix(fg, target, step as f32 / 20.0);
    }
    c
}

fn saturation(c: Rgb) -> f32 {
    let (r, g, b) = (f32::from(c.r), f32::from(c.g), f32::from(c.b));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if max == 0.0 { 0.0 } else { (max - min) / max }
}

/// The line around whatever is selected (tab, list row, command block): the
/// accent, no stronger than it takes to reach 3:1 on every surface it sits on.
pub fn selection_line(ui: &UiColors) -> Rgb {
    let around = [ui.bg_base, ui.bg_surface, ui.bg_raised, ui.accent_bg];
    (9..20)
        .map(|step| mix(ui.bg_raised, ui.accent, step as f32 / 20.0))
        .find(|c| around.iter().all(|b| contrast_ratio(*c, *b) >= 3.0))
        .unwrap_or(ui.accent)
}

/// The grey suggestion after the cursor: fainter than muted text, but still
/// readable (4.5:1) on the terminal background.
pub fn ghost_text(ui: &UiColors, bg: Rgb) -> Rgb {
    (14..20)
        .map(|step| mix(bg, ui.text_muted, step as f32 / 20.0))
        .find(|c| contrast_ratio(*c, bg) >= 4.5)
        .unwrap_or(ui.text_muted)
}

/// A full theme from terminal colors alone.
pub fn from_terminal(name: &'static str, t: TerminalColors, radii: Radii) -> Theme {
    let bg = t.background;
    let fg = t.foreground;
    let is_dark = relative_luminance(bg) < 0.18;
    let surface = mix(bg, fg, if is_dark { 0.06 } else { 0.035 });
    let raised = mix(bg, fg, if is_dark { 0.12 } else { 0.08 });
    // Menus, cards and the palette sit on `raised`.
    let surfaces = [bg, surface, raised];
    // The accent: the cursor if it is a real color, else blue, else red.
    let accent_src = [t.cursor, t.ansi[4], t.ansi[1]]
        .into_iter()
        .find(|c| saturation(*c) > 0.3)
        .unwrap_or(t.ansi[4]);
    let accent = ensure(accent_src, &[bg, surface, raised], 4.5);
    let accent_bg = mix(bg, accent, 0.16);
    let on_accent = [Rgb::hex(0x111111), Rgb::hex(0xffffff)]
        .into_iter()
        .max_by(|a, b| contrast_ratio(*a, accent).total_cmp(&contrast_ratio(*b, accent)))
        .unwrap_or(Rgb::hex(0xffffff));
    Theme {
        name,
        is_dark,
        ui: UiColors {
            bg_base: bg,
            bg_surface: surface,
            bg_raised: raised,
            border_subtle: mix(bg, fg, if is_dark { 0.16 } else { 0.14 }),
            text_primary: ensure(fg, &surfaces, 7.0),
            text_body: ensure(mix(fg, bg, 0.1), &surfaces, 4.5),
            text_muted: ensure(mix(fg, bg, 0.3), &surfaces, 4.5),
            accent,
            accent_fg: ensure(accent, &[accent_bg], 4.5),
            accent_bg,
            on_accent,
            success: ensure(t.ansi[2], &surfaces, 3.0),
            success_bright: ensure(t.ansi[10], &surfaces, 4.5),
            warning: ensure(t.ansi[3], &surfaces, 4.5),
            danger: ensure(t.ansi[1], &surfaces, 4.5),
            focus: ensure(t.ansi[12], &[bg], 3.0),
            track: mix(bg, fg, 0.2),
            track_strong: mix(bg, fg, 0.3),
        },
        terminal: t,
        radii,
        spacing: crate::SPACING,
        type_scale: crate::TYPOGRAPHY,
        motion: crate::MOTION,
    }
}

/// The same theme for macOS "Increase contrast": text reaches 7:1 (WCAG
/// AAA) on every surface, colors and lines reach 4.5:1, and the terminal's
/// own foreground and palette are pushed the same way.
pub fn high_contrast(t: &Theme) -> Theme {
    // Mid-tone surfaces (teal, slate...) can't carry 7:1 text at all; deepen
    // them first, toward black on dark themes and white on light ones.
    let (far, near) = if t.is_dark {
        (Rgb::hex(0xffffff), Rgb::hex(0x000000))
    } else {
        (Rgb::hex(0x000000), Rgb::hex(0xffffff))
    };
    let deepen = |bg: Rgb| {
        (0..=20)
            .map(|step| mix(bg, near, step as f32 / 20.0))
            .find(|c| contrast_ratio(far, *c) >= 7.5)
            .unwrap_or(near)
    };
    let mut ui = t.ui;
    ui.bg_base = deepen(ui.bg_base);
    ui.bg_surface = deepen(ui.bg_surface);
    ui.bg_raised = deepen(ui.bg_raised);
    ui.accent_bg = deepen(ui.accent_bg);
    let u = ui;
    let surfaces = [u.bg_base, u.bg_surface, u.bg_raised];
    let mut terminal = t.terminal;
    terminal.background = deepen(terminal.background);
    let term_bg = [terminal.background];
    ui.text_primary = ensure(u.text_primary, &surfaces, 7.0);
    ui.text_body = ensure(u.text_body, &surfaces, 7.0);
    ui.text_muted = ensure(u.text_muted, &surfaces, 7.0);
    ui.accent = ensure(u.accent, &surfaces, 4.5);
    ui.accent_fg = ensure(u.accent_fg, &[u.accent_bg], 7.0);
    ui.border_subtle = ensure(u.border_subtle, &surfaces, 3.0);
    ui.focus = ensure(u.focus, &surfaces, 4.5);
    ui.track = ensure(u.track, &surfaces, 3.0);
    ui.track_strong = ensure(u.track_strong, &surfaces, 3.0);
    for c in [
        &mut ui.success,
        &mut ui.success_bright,
        &mut ui.warning,
        &mut ui.danger,
    ] {
        *c = ensure(*c, &surfaces, 4.5);
    }
    terminal.foreground = ensure(terminal.foreground, &term_bg, 7.0);
    for (i, c) in terminal.ansi.iter_mut().enumerate() {
        // Index 0 and 8 are "black" on dark themes and "white" on light
        // ones: they are meant to sit close to the background.
        if i % 8 != 0 {
            *c = ensure(*c, &term_bg, 4.5);
        }
    }
    Theme { ui, terminal, ..*t }
}
