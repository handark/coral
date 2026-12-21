//! Coral design tokens.
//!
//! Source of truth for the visual language. The dark theme comes from the
//! *Creador de videos* app (`creador-videos/ui/style.css`): dark base, salmon
//! accent, rounded cards with subtle borders and teal toggles. UI code must
//! read colors and sizes from here instead of writing literals.

mod contrast;
pub mod derive;
pub mod import;
mod registry;

pub use contrast::{contrast_ratio, relative_luminance};
pub use registry::{Entry, Source, current, find, list, list_in, load, same_name, set_current};

/// An sRGB color with 8 bits per channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Builds a color from a `0xRRGGBB` literal.
    pub const fn hex(value: u32) -> Self {
        Self {
            r: ((value >> 16) & 0xff) as u8,
            g: ((value >> 8) & 0xff) as u8,
            b: (value & 0xff) as u8,
        }
    }

    /// Returns the color as `0xRRGGBB`.
    pub const fn to_hex(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }

    /// Returns the color as a CSS hex string, such as `#ff9985`.
    pub fn css(self) -> String {
        format!("#{:06x}", self.to_hex())
    }
}

/// Colors of the application chrome (sidebar, cards, menus, controls).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiColors {
    /// Window and terminal background.
    pub bg_base: Rgb,
    /// Cards, sidebar, menus.
    pub bg_surface: Rgb,
    /// Inputs, selects, hovered tabs.
    pub bg_raised: Rgb,
    /// 1 px borders and separators.
    pub border_subtle: Rgb,
    pub text_primary: Rgb,
    pub text_body: Rgb,
    pub text_muted: Rgb,
    /// Salmon accent: active tab, cursor, primary buttons.
    pub accent: Rgb,
    /// Text and icons on an accent-selected surface.
    pub accent_fg: Rgb,
    /// Background of a selected tab or card.
    pub accent_bg: Rgb,
    /// Text on a solid accent button.
    pub on_accent: Rgb,
    /// Toggle on, exit code 0.
    pub success: Rgb,
    /// Meters, running-process indicator.
    pub success_bright: Rgb,
    pub warning: Rgb,
    pub danger: Rgb,
    /// Keyboard focus ring.
    pub focus: Rgb,
    /// Meter track and toggle off.
    pub track: Rgb,
    pub track_strong: Rgb,
}

/// The 16 ANSI colors plus the terminal defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalColors {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub cursor_text: Rgb,
    pub selection_bg: Rgb,
    pub selection_fg: Rgb,
    /// Indexes 0-7 are normal, 8-15 bright.
    pub ansi: [Rgb; 16],
}

/// Corner radii in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radii {
    pub card: f32,
    pub control: f32,
    pub toggle: f32,
    pub bar: f32,
    pub icon: f32,
}

/// The spacing scale used by the reference app, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing {
    pub xxs: f32,
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
    /// Height of a list row (comfortable density).
    pub row: f32,
    /// Height of a list row (compact density).
    pub row_compact: f32,
}

/// A text style: size in points, weight (100-900) and tracking in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub weight: u16,
    pub tracking: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Typography {
    pub title: TextStyle,
    pub section: TextStyle,
    pub body: TextStyle,
    pub label: TextStyle,
    pub caption: TextStyle,
    pub button: TextStyle,
    pub mono: TextStyle,
}

/// Motion durations in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub fast_ms: u32,
    pub normal_ms: u32,
}

/// A complete theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub name: &'static str,
    pub is_dark: bool,
    pub ui: UiColors,
    pub terminal: TerminalColors,
    pub radii: Radii,
    pub spacing: Spacing,
    pub type_scale: Typography,
    pub motion: Motion,
}

pub const RADII: Radii = Radii {
    card: 10.0,
    control: 7.0,
    toggle: 12.0,
    bar: 6.0,
    icon: 4.0,
};

pub const SPACING: Spacing = Spacing {
    xxs: 6.0,
    xs: 9.0,
    sm: 12.0,
    md: 14.0,
    lg: 20.0,
    xl: 30.0,
    row: 48.0,
    row_compact: 44.0,
};

pub const TYPOGRAPHY: Typography = Typography {
    title: TextStyle {
        size: 25.0,
        weight: 700,
        tracking: -0.8,
    },
    section: TextStyle {
        size: 15.0,
        weight: 600,
        tracking: 0.0,
    },
    body: TextStyle {
        size: 14.0,
        weight: 400,
        tracking: 0.0,
    },
    label: TextStyle {
        size: 13.0,
        weight: 400,
        tracking: 0.0,
    },
    caption: TextStyle {
        size: 12.0,
        weight: 400,
        tracking: 0.0,
    },
    button: TextStyle {
        size: 15.0,
        weight: 650,
        tracking: 0.0,
    },
    mono: TextStyle {
        size: 13.0,
        weight: 400,
        tracking: 0.0,
    },
};

pub const MOTION: Motion = Motion {
    fast_ms: 120,
    normal_ms: 180,
};

/// Default theme, taken from *Creador de videos*.
pub const CORAL_DARK: Theme = Theme {
    name: "Coral Dark",
    is_dark: true,
    ui: UiColors {
        bg_base: Rgb::hex(0x16171b),
        bg_surface: Rgb::hex(0x232429),
        bg_raised: Rgb::hex(0x303138),
        border_subtle: Rgb::hex(0x38393f),
        text_primary: Rgb::hex(0xf4f4f6),
        text_body: Rgb::hex(0xd1d2d7),
        text_muted: Rgb::hex(0xb8b9c2),
        accent: Rgb::hex(0xff9985),
        accent_fg: Rgb::hex(0xffb19e),
        accent_bg: Rgb::hex(0x372826),
        on_accent: Rgb::hex(0x291614),
        success: Rgb::hex(0x409b83),
        success_bright: Rgb::hex(0x79ddbc),
        warning: Rgb::hex(0xf3ca78),
        danger: Rgb::hex(0xff6b6b),
        focus: Rgb::hex(0x9ac8ff),
        track: Rgb::hex(0x414249),
        track_strong: Rgb::hex(0x53545d),
    },
    terminal: TerminalColors {
        foreground: Rgb::hex(0xe6e6ea),
        background: Rgb::hex(0x16171b),
        cursor: Rgb::hex(0xff9985),
        cursor_text: Rgb::hex(0x291614),
        selection_bg: Rgb::hex(0x4a3330),
        selection_fg: Rgb::hex(0xf4f4f6),
        ansi: [
            Rgb::hex(0x2b2c33), // black
            Rgb::hex(0xff6b6b), // red
            Rgb::hex(0x5fd3a8), // green
            Rgb::hex(0xf3ca78), // yellow
            Rgb::hex(0x7fb2ff), // blue
            Rgb::hex(0xd7a0f0), // magenta
            Rgb::hex(0x6fd6dc), // cyan
            Rgb::hex(0xd1d2d7), // white
            Rgb::hex(0x767884), // bright black
            Rgb::hex(0xff8f8f), // bright red
            Rgb::hex(0x79ddbc), // bright green
            Rgb::hex(0xffd98f), // bright yellow
            Rgb::hex(0x9ac8ff), // bright blue
            Rgb::hex(0xf0b6ec), // bright magenta
            Rgb::hex(0x93e6ea), // bright cyan
            Rgb::hex(0xf4f4f6), // bright white
        ],
    },
    radii: RADII,
    spacing: SPACING,
    type_scale: TYPOGRAPHY,
    motion: MOTION,
};

/// Light counterpart of Coral Dark: the same salmon accent, darkened so it
/// reads on white.
pub const CORAL_LIGHT: Theme = Theme {
    name: "Coral Light",
    is_dark: false,
    ui: UiColors {
        bg_base: Rgb::hex(0xf6f6f8),
        bg_surface: Rgb::hex(0xffffff),
        bg_raised: Rgb::hex(0xebebef),
        border_subtle: Rgb::hex(0xdcdce2),
        text_primary: Rgb::hex(0x17181c),
        text_body: Rgb::hex(0x34353c),
        text_muted: Rgb::hex(0x5c5e69),
        accent: Rgb::hex(0xbf3f2b),
        accent_fg: Rgb::hex(0xa5321f),
        accent_bg: Rgb::hex(0xfbe6e1),
        on_accent: Rgb::hex(0xffffff),
        success: Rgb::hex(0x2a8a6e),
        success_bright: Rgb::hex(0x157457),
        warning: Rgb::hex(0x845a00),
        danger: Rgb::hex(0xc22b36),
        focus: Rgb::hex(0x2f6fd6),
        track: Rgb::hex(0xd8d8de),
        track_strong: Rgb::hex(0xc3c4cc),
    },
    terminal: TerminalColors {
        foreground: Rgb::hex(0x24252b),
        background: Rgb::hex(0xf6f6f8),
        cursor: Rgb::hex(0xbf3f2b),
        cursor_text: Rgb::hex(0xffffff),
        selection_bg: Rgb::hex(0xf5d2ca),
        selection_fg: Rgb::hex(0x17181c),
        ansi: [
            Rgb::hex(0x2b2c33), // black
            Rgb::hex(0xc22b36), // red
            Rgb::hex(0x1b7a52), // green
            Rgb::hex(0x845d00), // yellow
            Rgb::hex(0x2a60c4), // blue
            Rgb::hex(0x963cb3), // magenta
            Rgb::hex(0x0f7286), // cyan
            Rgb::hex(0x64666f), // white
            Rgb::hex(0x84868f), // bright black
            Rgb::hex(0xa3222c), // bright red
            Rgb::hex(0x166646), // bright green
            Rgb::hex(0x6b4b00), // bright yellow
            Rgb::hex(0x1f4ea6), // bright blue
            Rgb::hex(0x7b2c95), // bright magenta
            Rgb::hex(0x0a5d6d), // bright cyan
            Rgb::hex(0x2b2c33), // bright white
        ],
    },
    radii: RADII,
    spacing: SPACING,
    type_scale: TYPOGRAPHY,
    motion: MOTION,
};

/// How strongly a split pane without focus is drawn.
pub const UNFOCUSED_OPACITY: f32 = 0.9;

/// Every built-in theme.
pub const BUILT_IN: &[Theme] = &[CORAL_DARK, CORAL_LIGHT];

#[cfg(test)]
mod tests {
    #[test]
    fn high_contrast_reaches_aaa_on_every_built_in_and_ghostty_theme() {
        let mut themes: Vec<&Theme> = BUILT_IN.iter().collect();
        themes.extend(list().iter().filter_map(load));
        for t in themes {
            let h = derive::high_contrast(t);
            let u = h.ui;
            for bg in [u.bg_base, u.bg_surface, u.bg_raised] {
                for fg in [u.text_primary, u.text_body, u.text_muted] {
                    assert!(
                        contrast_ratio(fg, bg) >= 6.9,
                        "{}: text {fg:?} on {bg:?}",
                        t.name
                    );
                }
            }
            let fg = h.terminal.foreground;
            assert!(
                contrast_ratio(fg, h.terminal.background) >= 6.9,
                "{}: terminal text",
                t.name
            );
        }
    }

    use super::*;

    const AA_TEXT: f64 = 4.5;
    const AA_NON_TEXT: f64 = 3.0;

    fn assert_contrast(name: &str, fg: Rgb, bg: Rgb, min: f64) {
        let ratio = contrast_ratio(fg, bg);
        assert!(
            ratio >= min,
            "{name}: {} on {} is {ratio:.2}:1, needs {min}:1",
            fg.css(),
            bg.css()
        );
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(Rgb::hex(0xff9985).to_hex(), 0xff9985);
        assert_eq!(Rgb::hex(0x16171b).css(), "#16171b");
    }

    #[test]
    fn ui_text_meets_wcag_aa() {
        for theme in BUILT_IN {
            let ui = theme.ui;
            for (name, fg) in [
                ("text_primary", ui.text_primary),
                ("text_body", ui.text_body),
                ("text_muted", ui.text_muted),
                ("accent", ui.accent),
                ("danger", ui.danger),
                ("warning", ui.warning),
                ("success_bright", ui.success_bright),
            ] {
                assert_contrast(name, fg, ui.bg_base, AA_TEXT);
                assert_contrast(name, fg, ui.bg_surface, AA_TEXT);
                // `accent` on raised only paints marks; text uses accent_fg.
                if name != "accent" {
                    assert_contrast(name, fg, ui.bg_raised, AA_TEXT);
                    assert_contrast(name, fg, ui.accent_bg, AA_TEXT);
                }
            }
            assert_contrast("accent_fg", ui.accent_fg, ui.bg_raised, AA_TEXT);
            let bg = theme.terminal.background;
            assert_contrast("ghost text", derive::ghost_text(&ui, bg), bg, AA_TEXT);
            assert_contrast(
                "accent_fg on accent_bg",
                ui.accent_fg,
                ui.accent_bg,
                AA_TEXT,
            );
            assert_contrast("on_accent on accent", ui.on_accent, ui.accent, AA_TEXT);
        }
    }

    #[test]
    fn ui_controls_meet_non_text_contrast() {
        for theme in BUILT_IN {
            let ui = theme.ui;
            assert_contrast("focus ring", ui.focus, ui.bg_base, AA_NON_TEXT);
            assert_contrast("accent border", ui.accent, ui.bg_surface, AA_NON_TEXT);
            let line = derive::selection_line(&ui);
            for bg in [ui.bg_base, ui.bg_surface, ui.bg_raised, ui.accent_bg] {
                assert_contrast("selection line", line, bg, AA_NON_TEXT);
            }
        }
    }

    #[test]
    fn unfocused_panes_stay_readable() {
        for theme in BUILT_IN {
            let t = theme.terminal;
            for i in (1..8).chain(9..16) {
                let dimmed = derive::mix(t.background, t.ansi[i], UNFOCUSED_OPACITY);
                assert_contrast(&format!("dimmed ansi[{i}]"), dimmed, t.background, 4.0);
            }
            let fg = derive::mix(t.background, t.foreground, UNFOCUSED_OPACITY);
            assert_contrast("dimmed foreground", fg, t.background, 7.0);
        }
    }

    #[test]
    fn terminal_palette_is_readable() {
        for theme in BUILT_IN {
            let t = theme.terminal;
            assert_contrast("foreground", t.foreground, t.background, 7.0);
            // Colors 1-7 and 9-15 carry text. Black (0) is a background
            // color; bright black (8) is for dimmed text, so it gets the
            // non-text threshold.
            for i in (1..8).chain(9..16) {
                assert_contrast(&format!("ansi[{i}]"), t.ansi[i], t.background, AA_TEXT);
            }
            assert_contrast("ansi[8]", t.ansi[8], t.background, AA_NON_TEXT);
            assert_contrast("cursor", t.cursor, t.background, AA_NON_TEXT);
            assert_contrast("cursor_text", t.cursor_text, t.cursor, AA_TEXT);
            assert_contrast("selection", t.selection_fg, t.selection_bg, AA_TEXT);
        }
    }
}
