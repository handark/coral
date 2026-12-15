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

/// A full theme from terminal colors alone.
pub fn from_terminal(name: &'static str, t: TerminalColors, radii: Radii) -> Theme {
    let bg = t.background;
    let fg = t.foreground;
    let is_dark = relative_luminance(bg) < 0.18;
    let surface = mix(bg, fg, if is_dark { 0.06 } else { 0.035 });
    let raised = mix(bg, fg, if is_dark { 0.12 } else { 0.08 });
    let surfaces = [bg, surface];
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
