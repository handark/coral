//! Mouse reports for programs that ask for them (vim, htop, less, tmux).
//!
//! libghostty's encoder picks the protocol (X10, SGR…) and the tracking
//! mode the program turned on; we only describe the event in cells.

use libghostty_vt::key::Mods;
use libghostty_vt::mouse::{Action, Button, Encoder, EncoderSize, Event as GhosttyEvent, Position};
use libghostty_vt::terminal::Terminal;

/// Fake pixel size of a cell: the encoder works in pixels, we in cells.
const CELL_W: u32 = 10;
const CELL_H: u32 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseInput {
    pub action: MouseAction,
    /// `None` for motion with no button held.
    pub button: Option<MouseButton>,
    pub col: u16,
    pub row: u16,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

pub(crate) struct MouseReporter {
    encoder: Encoder<'static>,
    event: GhosttyEvent<'static>,
    held: u8,
}

impl MouseReporter {
    pub fn new() -> Option<Self> {
        let mut encoder = Encoder::new().ok()?;
        encoder.set_track_last_cell(true);
        Some(Self {
            encoder,
            event: GhosttyEvent::new().ok()?,
            held: 0,
        })
    }

    /// The bytes to send to the program, empty when its mode ignores the
    /// event (motion without a button in button-event mode, for example).
    pub fn report(&mut self, term: &Terminal<'_, '_>, m: &MouseInput) -> Vec<u8> {
        let cols = term.cols().unwrap_or(80);
        let rows = term.rows().unwrap_or(24);
        let wheel = matches!(
            m.button,
            Some(MouseButton::WheelUp | MouseButton::WheelDown)
        );
        if !wheel {
            match m.action {
                MouseAction::Press => self.held = self.held.saturating_add(1),
                MouseAction::Release => self.held = self.held.saturating_sub(1),
                MouseAction::Motion => {}
            }
        }
        self.encoder
            .set_options_from_terminal(term)
            .set_size(EncoderSize {
                screen_width: u32::from(cols.max(1)) * CELL_W,
                screen_height: u32::from(rows.max(1)) * CELL_H,
                cell_width: CELL_W,
                cell_height: CELL_H,
                padding_top: 0,
                padding_bottom: 0,
                padding_right: 0,
                padding_left: 0,
            })
            .set_any_button_pressed(self.held > 0);
        let mut mods = Mods::empty();
        mods.set(Mods::SHIFT, m.shift);
        mods.set(Mods::ALT, m.alt);
        mods.set(Mods::CTRL, m.ctrl);
        self.event
            .set_action(match m.action {
                MouseAction::Press => Action::Press,
                MouseAction::Release => Action::Release,
                MouseAction::Motion => Action::Motion,
            })
            .set_button(m.button.map(|b| match b {
                MouseButton::Left => Button::Left,
                MouseButton::Middle => Button::Middle,
                MouseButton::Right => Button::Right,
                MouseButton::WheelUp => Button::Four,
                MouseButton::WheelDown => Button::Five,
            }))
            .set_mods(mods)
            .set_position(Position {
                x: (u32::from(m.col) * CELL_W + CELL_W / 2) as f32,
                y: (u32::from(m.row) * CELL_H + CELL_H / 2) as f32,
            });
        let mut out = Vec::new();
        let _ = self.encoder.encode_to_vec(&self.event, &mut out);
        out
    }
}
