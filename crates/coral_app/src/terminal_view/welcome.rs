//! A new tab asks where to work: the folders used last, one key away.

use std::path::{Path, PathBuf};

use coral_editor::suggest::Past;

use super::*;

/// Rows shown, each with ⌃1…⌃5.
const FOLDERS: usize = 5;

pub(super) struct Folder {
    dir: PathBuf,
    branch: Option<String>,
    /// The last thing run there.
    last: String,
}

/// The folders used last, newest first, each with its last command. Leaves
/// out `here` and the commands that only move around.
fn used_folders(recent: &[Past], here: &Path) -> Vec<(PathBuf, String)> {
    let mut out: Vec<(PathBuf, String)> = Vec::new();
    for p in recent {
        let Some(dir) = p.cwd.as_deref().map(PathBuf::from) else {
            continue;
        };
        let first = p.command.split_whitespace().next().unwrap_or("");
        if matches!(first, "" | "cd" | "ls" | "pwd" | "clear" | "exit") {
            continue;
        }
        if dir != here && !out.iter().any(|(d, _)| *d == dir) {
            let line = p.command.lines().next().unwrap_or("").to_owned();
            out.push((dir, line));
        }
    }
    out
}

impl TerminalView {
    /// Looks for the folders in the background: some may be on a disk that
    /// takes a while to answer.
    pub fn show_welcome(&mut self, cx: &mut Context<Self>) {
        if !self.config.window.recent_folders {
            return;
        }
        let here = self.editor.cwd.clone();
        let task = cx.background_spawn(async move {
            let home = dirs::home_dir();
            used_folders(&crate::history::recent(), &here)
                .into_iter()
                .filter(|(d, _)| Some(d) != home.as_ref() && d.is_dir())
                .take(FOLDERS)
                .map(|(dir, last)| Folder {
                    branch: crate::git::branch(&dir),
                    dir,
                    // On screen without being asked for: no keys or tokens.
                    last: coral_ai::redact(&last).text,
                })
                .collect::<Vec<_>>()
        });
        self._welcome_task = Some(cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |v, cx| {
                v.welcome = found;
                cx.notify();
            });
        }));
    }

    /// The folders to offer: the shell may have moved since they were found.
    fn offered(&self) -> impl Iterator<Item = &Folder> {
        self.welcome.iter().filter(|f| f.dir != self.editor.cwd)
    }

    /// Puts the folders away for good, found already or not. Sending a command
    /// has to do it: the line empties at once but the shell takes a moment to
    /// say the command started, and the folders would flash in between.
    pub(super) fn dismiss_welcome(&mut self) {
        self.welcome.clear();
        self._welcome_task = None;
    }

    /// Whether the folders are on screen now. The first command run here, or
    /// Esc, puts them away for good.
    fn welcome_open(&self) -> bool {
        !self.welcome.is_empty()
            && self.editing()
            && self.editor.buf.is_empty()
            && self.editor.remote.is_none()
            && self.editor.menu.is_none()
            && self.find.is_none()
            && self.history_panel.is_none()
            && self.assist.panel.is_none()
            && self.assist.card.is_none()
            && self.run_at_prompt.is_none()
            && self.snapshot.as_ref().is_none_or(|s| {
                !s.blocks
                    .iter()
                    .any(|b| b.end_row.is_some() && !b.command.trim().is_empty())
            })
    }

    pub(super) fn welcome_key(&mut self, key: &str, mods: KeyMods, cx: &mut Context<Self>) -> bool {
        if !self.welcome_open() {
            return false;
        }
        if key == "escape" {
            self.dismiss_welcome();
            cx.notify();
            return true;
        }
        let Some(n) = ctrl_number(key, mods).filter(|n| *n < self.offered().count()) else {
            return false;
        };
        self.go_to_folder(n, cx);
        true
    }

    fn go_to_folder(&mut self, n: usize, cx: &mut Context<Self>) {
        let Some(f) = self.offered().nth(n) else {
            return;
        };
        self.run_at_prompt = Some(coral_editor::predict::cd_command(&f.dir.to_string_lossy()));
        self.dismiss_welcome();
        cx.notify();
    }

    pub(super) fn welcome_view(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        const ROW: f32 = 46.0;
        const CHROME: f32 = 92.0;
        if !self.welcome_open() {
            return None;
        }
        let l = *self.layout.borrow();
        let (_, y) = self.cell_pos(0, self.editor_anchor.1);
        let top = y + l.cell_h + px(20.0);
        // As many as fit under the prompt; a short pane shows none.
        let room = f32::from(l.bounds.size.height - top) - CHROME - 12.0;
        let fit = ((room / ROW).max(0.0) as usize).min(self.offered().count());
        if fit == 0 {
            return None;
        }
        let ui = theme().ui;
        let r = theme().radii;
        let mono = self.config.font.family.clone();
        let mut list = div().flex().flex_col();
        for (i, f) in self.offered().enumerate().take(fit) {
            let place = tildify(&f.dir);
            let name = f
                .dir
                .file_name()
                .map_or_else(|| place.clone(), |n| n.to_string_lossy().into_owned());
            let mut spoken = format!("{name}, {place}");
            if let Some(b) = &f.branch {
                spoken.push_str(&format!(", rama {b}"));
            }
            spoken.push_str(&format!(", último comando: {}", f.last));
            list = list.child(
                div()
                    .id(("folder", i))
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(spoken))
                    .aria_keyshortcuts(format!("Control+{}", i + 1))
                    .h(px(ROW))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .rounded(px(r.control))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(ui.bg_raised)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(ui.text_primary))
                                            .child(name),
                                    )
                                    .when_some(f.branch.clone(), |d, b| {
                                        d.child(
                                            div()
                                                .size(px(6.0))
                                                .rounded_full()
                                                .flex_none()
                                                .bg(rgb(theme().terminal.ansi[5])),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(12.0))
                                                .text_color(rgb(ui.text_body))
                                                .child(b),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(rgb(ui.text_muted))
                                    .child(place),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(230.0))
                            .truncate()
                            .font_family(mono.clone())
                            .text_size(px(12.0))
                            .text_color(rgb(ui.text_muted))
                            .child(f.last.clone()),
                    )
                    .child(crate::workspace::kbd(NUMBER_KEYS[i]))
                    .on_click(cx.listener(move |v, _, _, cx| v.go_to_folder(i, cx))),
            );
        }
        Some(
            div()
                .id("welcome")
                .role(gpui::Role::Group)
                .aria_label("Carpetas recientes")
                .absolute()
                .top(top)
                .left(px(4.0))
                .w(px(640.0))
                .max_w(l.bounds.size.width - px(16.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .font_family(UI_FONT)
                .text_size(px(13.0))
                .child(
                    div()
                        .px(px(12.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(ui.text_primary))
                                .child("¿Dónde trabajas ahora?"),
                        )
                        .child(
                            div()
                                .text_color(rgb(ui.text_muted))
                                .child("Escribe un comando o vuelve a una carpeta reciente."),
                        ),
                )
                .child(list),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn past(command: &str, cwd: Option<&str>) -> Past {
        Past {
            command: command.into(),
            cwd: cwd.map(Into::into),
            exit: Some(0),
        }
    }

    #[test]
    fn each_folder_once_with_what_was_done_there() {
        let recent = [
            past("ls", Some("/a")),
            past("cd /b", Some("/a")),
            past("npm test\n", Some("/a")),
            past("git push", Some("/here")),
            past("make", None),
            past("cargo run", Some("/b")),
            past("npm install", Some("/a")),
        ];
        let got = used_folders(&recent, Path::new("/here"));
        assert_eq!(
            got,
            [
                (PathBuf::from("/a"), "npm test".to_owned()),
                (PathBuf::from("/b"), "cargo run".to_owned()),
            ]
        );
    }

    #[test]
    fn numbers_need_control_alone() {
        let ctrl = KeyMods {
            ctrl: true,
            ..KeyMods::default()
        };
        assert_eq!(ctrl_number("1", ctrl), Some(0));
        assert_eq!(ctrl_number("0", ctrl), None);
        assert_eq!(ctrl_number("a", ctrl), None);
        assert_eq!(ctrl_number("1", KeyMods::default()), None);
    }
}
