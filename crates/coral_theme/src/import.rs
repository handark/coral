//! Readers for theme files from other terminals. Files come from disk and
//! may be anything: a bad line is skipped, never a panic.

use crate::{Rgb, TerminalColors};

/// `#rrggbb`, `rrggbb` or `#rgb`, with optional quotes.
pub fn parse_color(s: &str) -> Option<Rgb> {
    let s = s.trim().trim_matches(['\'', '"']).trim_start_matches('#');
    let hex = match s.len() {
        6 => s.to_owned(),
        3 => s.chars().flat_map(|c| [c, c]).collect(),
        _ => return None,
    };
    u32::from_str_radix(&hex, 16).ok().map(Rgb::hex)
}

/// Starting point for colors a file leaves out.
fn base() -> TerminalColors {
    crate::CORAL_DARK.terminal
}

/// Ghostty's `key = value` theme files (the iterm2-color-schemes set).
pub fn ghostty(text: &str) -> Option<TerminalColors> {
    let mut t = base();
    let (mut bg, mut fg, mut cursor, mut sel_bg, mut sel_fg, mut cursor_text) =
        (None, None, None, None, None, None);
    let mut found = 0;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "palette" => {
                if let Some((i, c)) = v.split_once('=')
                    && let (Ok(i), Some(c)) = (i.trim().parse::<usize>(), parse_color(c))
                    && i < 16
                {
                    t.ansi[i] = c;
                    found += 1;
                }
            }
            "background" => bg = parse_color(v),
            "foreground" => fg = parse_color(v),
            "cursor-color" => cursor = parse_color(v),
            "cursor-text" => cursor_text = parse_color(v),
            "selection-background" => sel_bg = parse_color(v),
            "selection-foreground" => sel_fg = parse_color(v),
            _ => {}
        }
    }
    finish(t, bg?, fg?, cursor, cursor_text, sel_bg, sel_fg, found)
}

#[allow(clippy::too_many_arguments)]
fn finish(
    mut t: TerminalColors,
    bg: Rgb,
    fg: Rgb,
    cursor: Option<Rgb>,
    cursor_text: Option<Rgb>,
    sel_bg: Option<Rgb>,
    sel_fg: Option<Rgb>,
    palette_entries: usize,
) -> Option<TerminalColors> {
    if palette_entries < 8 {
        return None;
    }
    t.background = bg;
    t.foreground = fg;
    t.cursor = cursor.unwrap_or(fg);
    t.cursor_text = cursor_text.unwrap_or(bg);
    t.selection_bg = sel_bg.unwrap_or_else(|| crate::derive::mix(bg, fg, 0.25));
    t.selection_fg = sel_fg.unwrap_or(fg);
    Some(t)
}

/// Warp's YAML themes: `background`, `foreground`, `accent` and
/// `terminal_colors: { normal: {...}, bright: {...} }`. Returns the colors,
/// the accent and the theme's own `name`.
pub fn warp(text: &str) -> Option<(TerminalColors, Option<Rgb>, Option<String>)> {
    const NAMES: [&str; 8] = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    let mut t = base();
    let (mut bg, mut fg, mut accent, mut name, mut cursor) = (None, None, None, None, None);
    let mut section = "";
    let mut found = 0;
    for raw in text.lines() {
        let line = raw.split(" #").next().unwrap_or("").trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let Some((k, v)) = line.trim().split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        match (indent, k) {
            (0, "background") => bg = parse_color(v),
            (0, "foreground") => fg = parse_color(v),
            (0, "accent") => accent = parse_color(v),
            (0, "cursor") => cursor = parse_color(v),
            (0, "name") => name = Some(v.trim_matches(['\'', '"']).to_owned()),
            (i, "normal" | "bright") if i > 0 => {
                section = if k == "normal" { "normal" } else { "bright" }
            }
            (i, color) if i > 0 && !section.is_empty() => {
                if let (Some(n), Some(c)) = (NAMES.iter().position(|x| *x == color), parse_color(v))
                {
                    t.ansi[n + if section == "bright" { 8 } else { 0 }] = c;
                    found += 1;
                }
            }
            _ => {}
        }
    }
    let colors = finish(t, bg?, fg?, cursor.or(accent), None, None, None, found)?;
    Some((colors, accent, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_in_every_spelling() {
        assert_eq!(parse_color("#ff9985"), Some(Rgb::hex(0xff9985)));
        assert_eq!(parse_color("'#FF9985'"), Some(Rgb::hex(0xff9985)));
        assert_eq!(parse_color("fff"), Some(Rgb::hex(0xffffff)));
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("zzzzzz"), None);
    }

    #[test]
    fn reads_a_ghostty_theme() {
        let text = "palette = 0=#21222c\npalette = 1=#ff5555\npalette = 2=#50fa7b\n\
            palette = 3=#f1fa8c\npalette = 4=#bd93f9\npalette = 5=#ff79c6\npalette = 6=#8be9fd\n\
            palette = 7=#f8f8f2\npalette = 15=#ffffff\nbackground = #282a36\nforeground = #f8f8f2\n\
            cursor-color = #f8f8f2\nselection-background = #44475a\n";
        let t = ghostty(text).unwrap();
        assert_eq!(t.background, Rgb::hex(0x282a36));
        assert_eq!(t.ansi[1], Rgb::hex(0xff5555));
        assert_eq!(t.ansi[15], Rgb::hex(0xffffff));
        assert_eq!(t.selection_bg, Rgb::hex(0x44475a));
        assert_eq!(t.cursor_text, Rgb::hex(0x282a36));
    }

    #[test]
    fn rejects_files_that_are_not_themes() {
        assert!(ghostty("font-size = 14\nbackground = #000000\nforeground = #ffffff").is_none());
        assert!(ghostty("").is_none());
        assert!(warp("hello: world").is_none());
    }

    #[test]
    fn reads_a_warp_theme() {
        let text = "accent: '#01a0e4'\nbackground: '#090300'\ndetails: darker\nforeground: '#a5a2a2'\n\
            terminal_colors:\n  bright:\n    black: '#5c5855'\n    red: '#e8bbd0'\n    green: '#3a3432'\n\
            \x20   yellow: '#4a4543'\n    blue: '#807d7c'\n    magenta: '#d6d5d4'\n    cyan: '#cdab53'\n    white: '#f7f7f7'\n\
            \x20 normal:\n    black: '#090300'\n    red: '#db2d20'\n    green: '#01a252'\n    yellow: '#fded02'\n\
            \x20   blue: '#01a0e4'\n    magenta: '#a16a94'\n    cyan: '#b5e4f4'\n    white: '#a5a2a2'\nname: test_theme\n";
        let (t, accent, name) = warp(text).unwrap();
        assert_eq!(t.background, Rgb::hex(0x090300));
        assert_eq!(t.ansi[1], Rgb::hex(0xdb2d20));
        assert_eq!(t.ansi[9], Rgb::hex(0xe8bbd0));
        assert_eq!(accent, Some(Rgb::hex(0x01a0e4)));
        assert_eq!(name.as_deref(), Some("test_theme"));
    }
}
