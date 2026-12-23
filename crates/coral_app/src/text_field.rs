//! A one-line text field: cursor, selection, undo, clipboard and accents
//! typed with dead keys. Tab names and the settings window use it.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use coral_editor::Buffer;
use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    ShapedLine, SharedString, Subscription, TextRun, UTF16Selection, Window, canvas, div, fill,
    point, prelude::*, px, size,
};

use crate::actions as act;
use crate::paint::{rgb, rgba};

pub enum FieldEvent {
    Changed,
    /// Enter.
    Submit,
    /// Esc.
    Cancel,
    /// The keyboard went somewhere else.
    Blur,
}

#[derive(Default)]
struct Drawn {
    line: Option<ShapedLine>,
    left: Pixels,
}

pub struct TextField {
    focus: FocusHandle,
    buf: Buffer,
    /// Text being composed (´ before a).
    marked: Option<String>,
    /// Shows dots, never copies, and VoiceOver reads no content.
    secret: bool,
    label: SharedString,
    placeholder: SharedString,
    drawn: Rc<RefCell<Drawn>>,
    _blur: Subscription,
}

impl EventEmitter<FieldEvent> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Only the first line, without control characters: this is a one-line field.
fn clean(text: &str) -> String {
    let line = if text.contains(['\n', '\r']) {
        text.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or_default()
    } else {
        text
    };
    line.chars().filter(|c| !c.is_control()).collect()
}

impl TextField {
    pub fn new(
        label: impl Into<SharedString>,
        placeholder: impl Into<SharedString>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let blur = cx.on_blur(&focus, window, |_, _, cx| {
            cx.emit(FieldEvent::Blur);
            cx.notify();
        });
        let mut buf = Buffer::new();
        buf.insert_raw(&clean(text));
        buf.break_undo();
        Self {
            focus,
            buf,
            marked: None,
            secret: false,
            label: label.into(),
            placeholder: placeholder.into(),
            drawn: Rc::default(),
            _blur: blur,
        }
    }

    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    /// An accent waits for its letter.
    pub fn composing(&self) -> bool {
        self.marked.is_some()
    }

    pub fn text(&self) -> &str {
        self.buf.text()
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buf.clear();
        self.buf.insert_raw(&clean(text));
        self.buf.break_undo();
        cx.notify();
    }

    pub fn set_label(&mut self, text: impl Into<SharedString>) {
        self.label = text.into();
    }

    pub fn set_placeholder(&mut self, text: impl Into<SharedString>) {
        self.placeholder = text.into();
    }

    pub fn select_all(&mut self) {
        self.buf.select_all();
    }

    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buf.insert_raw(&clean(text));
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(FieldEvent::Changed);
        cx.notify();
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if !self.secret
            && let Some(t) = self.buf.selected_text()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(t.to_owned()));
        }
    }

    fn cut(&mut self, cx: &mut Context<Self>) {
        if !self.secret && self.buf.selection().is_some() {
            self.copy(cx);
            self.buf.backspace();
            self.changed(cx);
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.insert(&text, cx);
        }
    }

    /// Returns true when the key was used.
    pub fn key(&mut self, key: &str, m: gpui::Modifiers, cx: &mut Context<Self>) -> bool {
        let sel = m.shift;
        let before = self.buf.text().to_owned();
        match key {
            "enter" => cx.emit(FieldEvent::Submit),
            "escape" => cx.emit(FieldEvent::Cancel),
            "left" if m.platform => self.buf.home(sel),
            "right" if m.platform => self.buf.end(sel),
            "left" if m.alt => self.buf.word_left_move(sel),
            "right" if m.alt => self.buf.word_right_move(sel),
            "left" => self.buf.left(sel),
            "right" => self.buf.right(sel),
            "home" | "up" => self.buf.home(sel),
            "end" | "down" => self.buf.end(sel),
            "backspace" if m.platform => {
                self.buf.kill_to_line_start();
            }
            "backspace" if m.alt => self.buf.delete_word_back(),
            "backspace" => self.buf.backspace(),
            "delete" if m.alt => self.buf.delete_word_forward(),
            "delete" => self.buf.delete_forward(),
            "a" if m.platform => self.buf.select_all(),
            "c" if m.platform => self.copy(cx),
            "x" if m.platform => self.cut(cx),
            "v" if m.platform => self.paste(cx),
            "z" if m.platform && m.shift => {
                self.buf.redo();
            }
            "z" if m.platform => {
                self.buf.undo();
            }
            "a" if m.control => self.buf.home(false),
            "e" if m.control => self.buf.end(false),
            _ => return false,
        }
        if self.buf.text() != before {
            cx.emit(FieldEvent::Changed);
        }
        cx.notify();
        true
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        // While composing, Enter and the arrows belong to the input method.
        if self.marked.is_none() && self.key(&ev.keystroke.key, ev.keystroke.modifiers, cx) {
            cx.stop_propagation();
        }
    }

    /// What is drawn: the text, or a dot for each character of a secret.
    fn shown(&self) -> String {
        if self.secret {
            "•".repeat(self.buf.text().chars().count())
        } else {
            self.buf.text().to_owned()
        }
    }

    /// From a byte offset in the text to one in what is drawn.
    fn to_shown(&self, i: usize) -> usize {
        if self.secret {
            self.buf.text()[..i].chars().count() * "•".len()
        } else {
            i
        }
    }

    fn offset_at(&self, x: Pixels) -> usize {
        let d = self.drawn.borrow();
        let Some(line) = &d.line else { return 0 };
        let i = line.closest_index_for_x(x - d.left);
        if !self.secret {
            return i.min(self.buf.text().len());
        }
        self.buf
            .text()
            .char_indices()
            .nth(i / "•".len())
            .map_or(self.buf.text().len(), |(b, _)| b)
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let at = self.offset_at(ev.position.x);
        match ev.click_count {
            1 => self.buf.move_to(at, ev.modifiers.shift),
            2 if !self.secret => self.buf.select_word_at(at),
            _ => self.buf.select_all(),
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if ev.pressed_button == Some(MouseButton::Left) {
            self.buf.move_to(self.offset_at(ev.position.x), true);
            cx.notify();
        }
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = coral_theme::current().ui;
        let focused = self.focus.is_focused(window);
        let empty = self.buf.is_empty() && self.marked.is_none();
        let cursor = self.to_shown(self.buf.cursor());
        let mut text = self.shown();
        let marked = self.marked.clone().unwrap_or_default();
        text.insert_str(cursor, &marked);
        let cursor = cursor + marked.len();
        let selection = self
            .buf
            .selection()
            .filter(|_| marked.is_empty())
            .map(|r| self.to_shown(r.start)..self.to_shown(r.end));
        let shown: SharedString = if empty {
            self.placeholder.clone()
        } else {
            text.into()
        };
        let color = if empty {
            ui.text_muted
        } else {
            ui.text_primary
        };
        let drawn = self.drawn.clone();
        let focus = self.focus.clone();
        let entity = cx.entity();
        let field = div().id("field");
        let field = if self.secret {
            field.role(gpui::Role::PasswordInput)
        } else {
            let at = self.buf.cursor();
            let from = self
                .buf
                .selection()
                .map_or(at, |r| if r.start == at { r.end } else { r.start });
            crate::a11y::editable(field, self.buf.text().to_owned(), from, at)
        };
        field
            .aria_label(self.label.clone())
            .aria_placeholder(self.placeholder.clone())
            .key_context("TextField")
            .track_focus(&self.focus)
            .w_full()
            .h(px(18.0))
            .overflow_hidden()
            .cursor_text()
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|f, _: &act::Copy, _, cx| f.copy(cx)))
            .on_action(cx.listener(|f, _: &act::Cut, _, cx| f.cut(cx)))
            .on_action(cx.listener(|f, _: &act::Paste, _, cx| f.paste(cx)))
            .on_action(cx.listener(|f, _: &act::SelectAll, _, cx| {
                f.buf.select_all();
                cx.notify();
            }))
            .on_action(cx.listener(|f, _: &act::Undo, _, cx| {
                f.buf.undo();
                f.changed(cx);
            }))
            .on_action(cx.listener(|f, _: &act::Redo, _, cx| {
                f.buf.redo();
                f.changed(cx);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                canvas(
                    move |_, window, _| {
                        let style = window.text_style();
                        let run = TextRun {
                            len: shown.len(),
                            font: style.font(),
                            color: rgb(color).into(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let fs = style.font_size.to_pixels(window.rem_size());
                        window
                            .text_system()
                            .shape_line(shown.clone(), fs, &[run], None)
                    },
                    move |bounds: Bounds<Pixels>, line, window, cx| {
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, entity.clone()),
                            cx,
                        );
                        // Long text scrolls so the cursor is always in view.
                        let at = if empty {
                            px(0.0)
                        } else {
                            line.x_for_index(cursor)
                        };
                        let room = bounds.size.width - px(2.0);
                        let shift = if focused && at > room {
                            at - room
                        } else {
                            px(0.0)
                        };
                        let left = bounds.left() - shift;
                        if focused && let Some(r) = &selection {
                            let (a, b) = (line.x_for_index(r.start), line.x_for_index(r.end));
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(left + a, bounds.top()),
                                    size(b - a, bounds.size.height),
                                ),
                                rgba(ui.focus, 0.35),
                            ));
                        }
                        let _ = line.paint(
                            point(left, bounds.top()),
                            bounds.size.height,
                            gpui::TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                        if focused {
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(left + at, bounds.top() + px(1.0)),
                                    size(px(1.5), bounds.size.height - px(2.0)),
                                ),
                                rgb(ui.accent),
                            ));
                        }
                        *drawn.borrow_mut() = Drawn {
                            line: (!empty).then_some(line),
                            left,
                        };
                    },
                )
                .size_full(),
            )
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let marked: Vec<u16> = self.marked.as_deref()?.encode_utf16().collect();
        let end = range.end.min(marked.len());
        let start = range.start.min(end);
        *adjusted = Some(start..end);
        Some(String::from_utf16_lossy(&marked[start..end]))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let n = self
            .marked
            .as_deref()
            .map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection {
            range: n..n,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_deref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if !text.is_empty() {
            self.insert(text, cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _selected: Option<Range<usize>>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        bounds: Bounds<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        _point: gpui::Point<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn pasted_text_becomes_one_line() {
        assert_eq!(clean("\n  sk-abc\t \nmás"), "sk-abc");
        assert_eq!(clean("a b "), "a b ");
        assert_eq!(clean(" "), " ");
        assert_eq!(clean("\n\n"), "");
    }
}
