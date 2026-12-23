//! The helping hand at the prompt: how to start the project you just
//! entered, what you usually run next, `# pregunta` to Claude and «Explicar»
//! on a failed command.
//!
//! Local guesses (project files, history) come first and cost nothing;
//! Claude is only asked when you ask, and every request shows what was sent.

use coral_i18n::{t, tn};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use coral_ai::{AiError, Receipt};
use coral_project::Step;

use super::*;

#[derive(Default)]
pub(super) struct Assist {
    /// The card over the prompt with the project's steps.
    pub card: Option<Card>,
    /// Steps of the project in the current folder, for the grey hint.
    project: Option<(PathBuf, Vec<Step>, String)>,
    /// Commands run in that folder this session.
    ran: HashSet<String>,
    /// Folders whose card was shown already this session.
    seen: HashSet<PathBuf>,
    pub panel: Option<Panel>,
    /// Where the grey hint on an empty prompt comes from: the name of its
    /// text in the catalog.
    pub next_source: Option<&'static str>,
    last_block: u64,
    watched_dir: Option<PathBuf>,
    detect_task: Option<gpui::Task<()>>,
    ai_task: Option<gpui::Task<()>>,
}

impl Assist {
    /// Writes the project card again after a change of language. What an AI
    /// answered stays as it came.
    pub(super) fn translate(&mut self) {
        if let Some((dir, steps, title)) = &mut self.project
            && let Some(p) = coral_project::detect(dir)
        {
            (*steps, *title) = (p.steps, p.title);
        }
        let Some(card) = self.card.as_mut().filter(|c| c.receipt.is_none()) else {
            return;
        };
        if card.unknown {
            card.title = t!("assist.unknown_project").into();
        } else if let Some(p) = coral_project::detect(&card.dir) {
            (card.title, card.steps, card.extras) = (p.title, p.steps, p.extras);
        }
    }
}

pub(super) struct Card {
    dir: PathBuf,
    title: String,
    /// «Lo deduje de …» or «Según Claude».
    sources: Vec<String>,
    steps: Vec<Step>,
    extras: Vec<Step>,
    /// A folder with a README we do not understand: offer Claude.
    unknown: bool,
    loading: bool,
    error: Option<String>,
    receipt: Option<Receipt>,
}

pub(super) enum Panel {
    Thinking {
        title: String,
        detail: String,
    },
    Answer {
        title: String,
        body: String,
        /// Put in the editor already; shown so the panel makes sense alone.
        command: Option<String>,
        footer: String,
        local: bool,
    },
    /// No API key yet.
    Setup,
    /// What is about to be sent, waiting for a yes.
    Preview {
        job: Box<Job>,
        /// The server that gets it.
        host: String,
        scroll: gpui::ScrollHandle,
    },
    Error {
        title: String,
        message: String,
    },
}

/// A request to the AI, ready to send.
pub(super) struct Job {
    ask: Ask,
    title: String,
    prompt: coral_ai::Prompt,
}

/// Height the note about a red underline takes next to the prompt.
pub(super) const PROBLEM_ROOM: f32 = 30.0;

/// Other commands of the project shown under its steps.
const EXTRAS: usize = 5;

/// Folder history says you know: no card for it.
const FAMILIAR_RUNS: usize = 3;

impl TerminalView {
    fn ai_settings(&self) -> coral_ai::Settings {
        let a = &self.config.ai;
        coral_ai::Settings {
            // Config::parse already rejected unknown names.
            provider: coral_ai::Provider::parse(&a.provider)
                .unwrap_or(coral_ai::Provider::Anthropic),
            base_url: a.base_url.clone(),
            fast_model: a.fast_model.clone(),
            smart_model: a.smart_model.clone(),
            monthly_limit_usd: a.monthly_limit_usd,
            excluded_dirs: a.excluded_dirs.clone(),
        }
    }

    fn ai_context(&self) -> coral_ai::Context {
        let recent = recent_commands(&self.command_blocks(), &self.ai_settings());
        if let Some((host, dir)) = &self.editor.remote {
            return coral_ai::Context {
                cwd: t!("assist.ssh_place", place = format!("{host}:{dir}")),
                project: None,
                recent_commands: recent,
            };
        }
        coral_ai::Context {
            cwd: tildify(&self.editor.cwd),
            project: self.assist.project.as_ref().map(|p| p.2.clone()),
            recent_commands: recent,
        }
    }

    /// Called on every render: follows folder changes and finished
    /// commands.
    pub(super) fn assist_tick(&mut self, cx: &mut Context<Self>) {
        // Over ssh the folder and the project are on the other machine.
        if !self.editing() || self.editor.remote.is_some() {
            return;
        }
        if self.assist.watched_dir.as_deref() != Some(self.editor.cwd.as_path()) {
            let dir = self.editor.cwd.clone();
            self.assist.watched_dir = Some(dir.clone());
            self.assist_dir_changed(dir, cx);
        }
        let Some(snap) = self.snapshot.clone() else {
            return;
        };
        let Some(last) = snap
            .blocks
            .iter()
            .rev()
            .find(|b| b.end_row.is_some() && b.output_row.is_some())
        else {
            return;
        };
        if last.id <= self.assist.last_block {
            return;
        }
        self.assist.last_block = last.id;
        let cmd = last.command.trim().to_owned();
        if cmd.is_empty() {
            return;
        }
        self.assist.ran.insert(cmd.clone());
        // Something ran: the card did its job.
        if self
            .assist
            .card
            .as_ref()
            .is_some_and(|c| !c.loading && c.dir == self.editor.cwd)
        {
            self.assist.card = None;
        }
        if !matches!(self.assist.panel, Some(Panel::Thinking { .. })) {
            self.assist.panel = None;
        }
        self.update_next(&cmd);
    }

    /// The grey hint on an empty prompt: history's habit first, then the
    /// project's next setup step.
    fn update_next(&mut self, last: &str) {
        let recent = crate::history::recent();
        let cwd = self.editor.cwd.to_string_lossy().into_owned();
        if let Some(n) = coral_editor::predict::next_command(&recent, last, Some(&cwd)) {
            self.editor.next = Some(n);
            self.assist.next_source = Some("assist.next_usual");
            return;
        }
        self.editor.next = None;
        self.assist.next_source = None;
        if let Some((dir, steps, _)) = &self.assist.project
            && *dir == self.editor.cwd
            && let Some(s) = steps
                .iter()
                .find(|s| !self.assist.ran.contains(s.command.trim()) && s.command != last)
        {
            self.editor.next = Some(s.command.clone());
            self.assist.next_source = Some("assist.next_project");
        }
    }

    fn assist_dir_changed(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.assist.card = None;
        self.assist.project = None;
        self.assist.ran.clear();
        self.editor.next = None;
        self.assist.next_source = None;
        self.assist.detect_task = None;
        if !self.config.ai.project_card {
            return;
        }
        let familiar = {
            let recent = crate::history::recent();
            let d = dir.to_string_lossy();
            recent
                .iter()
                .filter(|p| p.cwd.as_deref() == Some(d.as_ref()))
                .take(FAMILIAR_RUNS)
                .count()
                >= FAMILIAR_RUNS
        };
        let show_card = !familiar && !self.assist.seen.contains(&dir);
        let probe = dir.clone();
        let task = cx.background_spawn(async move {
            let project = coral_project::detect(&probe);
            let unknown = project.is_none()
                && probe.join(".git").exists()
                && coral_project::unknown_with_readme(&probe).is_some();
            (project, unknown)
        });
        self.assist.detect_task = Some(cx.spawn(async move |this, cx| {
            let (project, unknown) = task.await;
            let _ = this.update(cx, |v, cx| {
                if v.editor.cwd != dir {
                    return;
                }
                if let Some(p) = project {
                    v.assist.project = Some((dir.clone(), p.steps.clone(), p.title.clone()));
                    if show_card {
                        v.assist.seen.insert(dir.clone());
                        v.assist.card = Some(Card {
                            dir: dir.clone(),
                            title: p.title,
                            sources: p.sources,
                            steps: p.steps,
                            extras: p.extras,
                            unknown: false,
                            loading: false,
                            error: None,
                            receipt: None,
                        });
                        let first = v.assist.project.as_ref().and_then(|p| p.1.first().cloned());
                        if v.editor.next.is_none()
                            && let Some(s) = first
                        {
                            v.editor.next = Some(s.command);
                            v.assist.next_source = Some("assist.first_project");
                        }
                    }
                } else if unknown && show_card && v.config.ai.enabled {
                    v.assist.seen.insert(dir.clone());
                    v.assist.card = Some(Card {
                        dir: dir.clone(),
                        title: t!("assist.unknown_project").into(),
                        sources: Vec::new(),
                        steps: Vec::new(),
                        extras: Vec::new(),
                        unknown: true,
                        loading: false,
                        error: None,
                        receipt: None,
                    });
                }
                cx.notify();
            });
        }));
    }

    /// Shows the card for this folder again (palette).
    pub(super) fn show_project(
        &mut self,
        _: &act::ShowProject,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.assist.seen.remove(&self.editor.cwd);
        self.assist.watched_dir = None;
        let dir = self.editor.cwd.clone();
        self.assist.watched_dir = Some(dir.clone());
        // Force the card even for familiar folders.
        let probe = dir.clone();
        let task = cx.background_spawn(async move {
            let p = coral_project::detect(&probe);
            let readme = coral_project::unknown_with_readme(&probe).is_some();
            (p, readme)
        });
        self.assist.detect_task = Some(cx.spawn(async move |this, cx| {
            let (project, readme) = task.await;
            let _ = this.update(cx, |v, cx| {
                v.assist.seen.insert(dir.clone());
                v.assist.card = Some(match project {
                    Some(p) => {
                        v.assist.project = Some((dir.clone(), p.steps.clone(), p.title.clone()));
                        Card {
                            dir: dir.clone(),
                            title: p.title,
                            sources: p.sources,
                            steps: p.steps,
                            extras: p.extras,
                            unknown: false,
                            loading: false,
                            error: None,
                            receipt: None,
                        }
                    }
                    None => Card {
                        dir: dir.clone(),
                        title: t!("assist.unknown_project").into(),
                        sources: Vec::new(),
                        steps: Vec::new(),
                        extras: Vec::new(),
                        unknown: true,
                        loading: false,
                        error: (!readme).then(|| t!("assist.unknown_project_text").to_owned()),
                        receipt: None,
                    },
                });
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Esc closes what the assistant shows; Enter on `# …` asks.
    /// Returns true when the key was used.
    pub(super) fn assist_key(&mut self, key: &str, mods: KeyMods, cx: &mut Context<Self>) -> bool {
        let plain = !mods.cmd && !mods.ctrl && !mods.alt && !mods.shift;
        if key == "escape" && plain && self.editor.menu.is_none() {
            if self.close_panel(cx) {
                return true;
            }
            if !self.editor.uses_escape() && self.assist.card.take().is_some() {
                cx.notify();
                return true;
            }
            return false;
        }
        if self.editor.buf.is_empty() && self.answer_key(key, mods, cx) {
            return true;
        }
        if key == "enter" && plain && self.editor.menu.is_none() {
            let text = self.editor.buf.text().trim().to_owned();
            if text.starts_with('#') && text.len() > 1 && !text.contains('\n') {
                self.ask(text, cx);
                return true;
            }
        }
        false
    }

    /// Keys for the buttons of the open panel or card, while nothing is
    /// typed: everything the mouse can do.
    fn answer_key(&mut self, key: &str, mods: KeyMods, cx: &mut Context<Self>) -> bool {
        let plain = !mods.cmd && !mods.ctrl && !mods.alt;
        let number = ctrl_number(key, mods);
        match &self.assist.panel {
            Some(Panel::Preview { scroll, .. }) => {
                match key {
                    "enter" if plain => self.send_previewed(mods.shift, cx),
                    "up" | "down" if plain && !mods.shift => {
                        let step = px(if key == "up" { 51.0 } else { -51.0 });
                        let mut at = scroll.offset();
                        at.y = (at.y + step).min(px(0.0)).max(-scroll.max_offset().y);
                        scroll.set_offset(at);
                        cx.notify();
                    }
                    _ => return false,
                }
                true
            }
            Some(Panel::Setup) if key == "enter" && plain && !mods.shift => {
                self.connect_ai(cx);
                true
            }
            Some(Panel::Answer {
                command: Some(c), ..
            }) if number == Some(0) => {
                self.use_step(c.clone(), cx);
                true
            }
            Some(_) => false,
            None => {
                let Some(card) = &self.assist.card else {
                    return false;
                };
                let Some(n) = number.filter(|_| card.dir == self.editor.cwd) else {
                    return false;
                };
                if card.unknown {
                    if n == 0 && !card.loading {
                        self.ask_project(cx);
                    }
                    return n == 0;
                }
                let steps = card.steps.iter().chain(card.extras.iter().take(EXTRAS));
                let Some(cmd) = steps.map(|s| s.command.clone()).nth(n) else {
                    return false;
                };
                self.use_step(cmd, cx);
                true
            }
        }
    }

    /// `# ve al repo de enviared` jumps with history; anything else goes to
    /// Claude and comes back as a command in the editor.
    fn ask(&mut self, text: String, cx: &mut Context<Self>) {
        let question = text.trim_start_matches('#').trim().to_owned();
        if let Some(keys) = coral_editor::predict::nav_keywords(&text) {
            let recent = crate::history::recent();
            if let Some(dir) = coral_editor::predict::jump_target(&keys, &recent) {
                let cmd = coral_editor::predict::cd_command(&dir);
                self.editor.buf.set_text(&cmd);
                self.editor.menu = None;
                self.assist.card = None;
                self.assist.panel = Some(Panel::Answer {
                    title: question,
                    body: t!("assist.jump").into(),
                    command: Some(cmd),
                    footer: t!("assist.jump_source").into(),
                    local: true,
                });
                self.editor_touched();
                cx.notify();
                return;
            }
        }
        let prompt = coral_ai::command_prompt(&self.ai_context(), &question);
        self.start_ai(
            Job {
                ask: Ask::Question,
                title: question,
                prompt,
            },
            cx,
        );
    }

    /// The settings window has the key and the provider.
    fn connect_ai(&mut self, cx: &mut Context<Self>) {
        self.assist.panel = None;
        cx.emit(super::TerminalEvent::ConnectAi);
        cx.notify();
    }

    /// Puts a command the assistant wrote in the editor, unless the user is
    /// in the middle of typing something or a program is running.
    fn offer_command(&mut self, command: &str) -> bool {
        let free = self.editor.buf.is_empty() && self.editing();
        if free {
            self.editor.buf.set_text(command);
        }
        free
    }

    /// Where a request that cannot go on says why.
    fn ai_failed(&mut self, ask: &Ask, title: String, e: AiError) {
        if let Ask::Project(dir) = ask {
            if let Some(card) = self.assist.card.as_mut().filter(|c| c.dir == *dir) {
                card.loading = false;
                if !matches!(e, AiError::NoKey(_)) {
                    card.error = Some(e.to_string());
                    return;
                }
            } else {
                return;
            }
        }
        self.assist.panel = Some(match e {
            AiError::NoKey(_) => Panel::Setup,
            e => Panel::Error {
                title,
                message: e.to_string(),
            },
        });
    }

    /// Checks that a request can be sent and shows it first, unless the user
    /// turned that off or it stays on this Mac.
    fn start_ai(&mut self, job: Job, cx: &mut Context<Self>) {
        let settings = self.ai_settings();
        let dir = match &job.ask {
            Ask::Project(dir) => dir,
            _ => &self.editor.cwd,
        };
        let stop = if !self.config.ai.enabled {
            Some(AiError::Setup(t!("assist.disabled").into()))
        } else if coral_ai::is_excluded(&settings, dir) {
            Some(AiError::Excluded)
        } else {
            None
        };
        if let Some(e) = stop {
            self.ai_failed(&job.ask, job.title, e);
            cx.notify();
            return;
        }
        // The question leaves the editor (⌘Z brings it back); a command
        // being typed while «Explicar» works stays where it is.
        if job.ask == Ask::Question {
            self.editor.set_aside();
        }
        let host = coral_ai::destination(&settings).filter(|_| self.config.ai.confirm_send);
        let Some(host) = host else {
            self.send_ai(job, cx);
            return;
        };
        if !matches!(job.ask, Ask::Project(_)) {
            self.assist.card = None;
            self.assist.panel = Some(Panel::Thinking {
                title: job.title.clone(),
                detail: t!("assist.preparing").into(),
            });
        }
        let check = cx.background_spawn(async move { coral_ai::ready(&settings) });
        self.assist.ai_task = Some(cx.spawn(async move |this, cx| {
            let result = check.await;
            let _ = this.update(cx, |v, cx| {
                v.assist.ai_task = None;
                match result {
                    Ok(()) => {
                        v.assist.panel = Some(Panel::Preview {
                            job: Box::new(job),
                            host,
                            scroll: gpui::ScrollHandle::new(),
                        });
                    }
                    Err(e) => v.ai_failed(&job.ask, job.title, e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// «Enviar» on the preview; `always` stops showing it from now on.
    fn send_previewed(&mut self, always: bool, cx: &mut Context<Self>) {
        let Some(Panel::Preview { job, .. }) = self.assist.panel.take() else {
            return;
        };
        if always && let Err(e) = crate::settings::write(&[("ai", "confirm_send", "false".into())])
        {
            self.ai_failed(&job.ask, job.title, AiError::Setup(e));
            cx.notify();
            return;
        }
        self.send_ai(*job, cx);
    }

    /// Esc or «Cancelar».
    fn close_panel(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(panel) = self.assist.panel.take() else {
            return false;
        };
        self.assist.ai_task = None;
        // Nothing was sent: the question goes back where it was typed.
        if let Panel::Preview { job, .. } = panel {
            if job.ask == Ask::Question && self.editor.buf.is_empty() {
                self.editor.buf.set_text(&format!("# {}", job.title));
                self.editor_touched();
            }
            if let Some(card) = self.assist.card.as_mut() {
                card.loading = false;
            }
        }
        cx.notify();
        true
    }

    /// Runs an AI request in the background; the command it returns lands in
    /// the editor if that is empty.
    fn send_ai(&mut self, job: Job, cx: &mut Context<Self>) {
        let settings = self.ai_settings();
        let Job { ask, title, prompt } = job;
        if let Ask::Project(dir) = ask {
            self.send_project(settings, dir, prompt, cx);
            return;
        }
        self.assist.card = None;
        self.assist.panel = Some(Panel::Thinking {
            title: title.clone(),
            detail: match ask {
                Ask::Explain => t!("assist.reading_output", who = reader(settings.provider)),
                _ => t!("assist.asking", who = settings.provider.label()),
            },
        });
        let explain = ask == Ask::Explain;
        let task = cx.background_spawn(async move {
            if explain {
                coral_ai::explain(&settings, &prompt)
                    .map(|e| (e.explanation, e.fixed_command, receipt_line(&e.receipt)))
            } else {
                coral_ai::command_for(&settings, &prompt)
                    .map(|a| (a.explanation, a.command, receipt_line(&a.receipt)))
            }
        });
        self.assist.ai_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                v.assist.ai_task = None;
                match result {
                    Ok((explanation, command, footer)) => {
                        let command = (!command.is_empty()).then_some(command);
                        let placed = command.as_deref().map(|c| v.offer_command(c));
                        let body = answer_body(&explanation, &ask, placed);
                        v.assist.panel = Some(Panel::Answer {
                            title,
                            body,
                            command,
                            footer,
                            local: false,
                        });
                    }
                    Err(e) => v.ai_failed(&ask, title, e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// «Explicar» on a failed command.
    pub(super) fn explain_block(&mut self, b: &BlockInfo, cx: &mut Context<Self>) {
        let title = t!("assist.why", command = one_line(&b.command, 60));
        // The pane may have left the excluded folder where this ran.
        if ran_in_excluded(b, &self.ai_settings()) {
            let e = AiError::Setup(t!("assist.excluded_command").into());
            self.ai_failed(&Ask::Explain, title, e);
            cx.notify();
            return;
        }
        let failure = coral_ai::Failure {
            command: b.command.clone(),
            exit: b.exit.unwrap_or(1),
            output: self.block_output(b),
        };
        let job = Job {
            ask: Ask::Explain,
            title,
            prompt: coral_ai::explain_prompt(&self.ai_context(), &failure),
        };
        self.selected_block = None;
        self.hovered_block = None;
        self.start_ai(job, cx);
    }

    pub(super) fn explain_last_error(
        &mut self,
        _: &act::ExplainError,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pull_snapshot();
        let b = self.selected().filter(BlockInfo::failed).or_else(|| {
            self.command_blocks()
                .into_iter()
                .rev()
                .find(|b| b.failed() && b.end_row.is_some())
        });
        match b {
            Some(b) => self.explain_block(&b, cx),
            None => {
                self.assist.panel = Some(Panel::Error {
                    title: t!("assist.explain").into(),
                    message: t!("assist.nothing_failed").into(),
                });
                cx.notify();
            }
        }
    }

    /// The unknown-project card's «Preguntar a Claude».
    fn ask_project(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.assist.card.as_mut() else {
            return;
        };
        card.loading = true;
        card.error = None;
        let dir = card.dir.clone();
        let title = card.title.clone();
        let ctx = self.ai_context();
        let probe = dir.clone();
        let task = cx.background_spawn(async move {
            let mut files: Vec<String> = std::fs::read_dir(&probe)
                .map(|rd| {
                    rd.filter_map(Result::ok)
                        .filter_map(|e| e.file_name().into_string().ok())
                        // Never even name env files.
                        .filter(|n| !n.starts_with(".env"))
                        .collect()
                })
                .unwrap_or_default();
            files.sort();
            files.truncate(80);
            let readme = coral_project::unknown_with_readme(&probe)
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default();
            coral_ai::project_prompt(&ctx, &files, &readme)
        });
        self.assist.ai_task = Some(cx.spawn(async move |this, cx| {
            let prompt = task.await;
            let _ = this.update(cx, |v, cx| {
                let job = Job {
                    ask: Ask::Project(dir),
                    title,
                    prompt,
                };
                v.start_ai(job, cx);
            });
        }));
        cx.notify();
    }

    fn send_project(
        &mut self,
        settings: coral_ai::Settings,
        dir: PathBuf,
        prompt: coral_ai::Prompt,
        cx: &mut Context<Self>,
    ) {
        if let Some(card) = self.assist.card.as_mut() {
            card.loading = true;
        }
        let task = cx.background_spawn(async move { coral_ai::project_steps(&settings, &prompt) });
        self.assist.ai_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                let Some(card) = v.assist.card.as_mut().filter(|c| c.dir == dir) else {
                    return;
                };
                card.loading = false;
                match result {
                    Ok(g) => {
                        card.title = g.title.clone();
                        card.unknown = false;
                        card.sources = vec![
                            t!("assist.the_readme").into(),
                            t!("assist.the_files").into(),
                        ];
                        card.steps = g
                            .steps
                            .iter()
                            .map(|(c, n)| Step {
                                command: c.clone(),
                                note: n.clone(),
                            })
                            .collect();
                        card.receipt = Some(g.receipt);
                        v.assist.project = Some((dir.clone(), card.steps.clone(), g.title));
                        if v.editor.buf.is_empty()
                            && let Some(s) = card.steps.first()
                        {
                            v.editor.next = Some(s.command.clone());
                            v.assist.next_source = Some("assist.first_ai");
                        }
                    }
                    Err(e) => v.ai_failed(&Ask::Project(dir), String::new(), e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// A step clicked on the card goes to the editor, ready to run.
    fn use_step(&mut self, command: String, cx: &mut Context<Self>) {
        if !self.editing() {
            return;
        }
        self.editor.buf.set_text(&command);
        self.editor.menu = None;
        self.editor_touched();
        cx.notify();
    }

    // ---- views ----------------------------------------------------------

    /// Top or bottom anchor for a box over the prompt: above it when there
    /// is room, else below.
    fn over_prompt<E: Styled>(&self, d: E, room: f32) -> E {
        let l = *self.layout.borrow();
        let (_, y) = self.cell_pos(0, self.editor_anchor.1);
        // Leaves room for the note about a red underline on the same side.
        let gap = |below| {
            if self.problem_below == Some(below) {
                px(8.0 + PROBLEM_ROOM)
            } else {
                px(8.0)
            }
        };
        if y > px(room) {
            d.bottom(l.bounds.size.height - y + gap(false))
        } else {
            d.top(y + l.cell_h + gap(true))
        }
    }

    fn assist_hidden(&self) -> bool {
        !self.editing()
            || self.editor.remote.is_some()
            || self.find.is_some()
            || self.history_panel.is_some()
            || self.editor.menu.is_some()
    }

    pub(super) fn project_card_view(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let card = self.assist.card.as_ref()?;
        if self.assist_hidden() || self.assist.panel.is_some() || card.dir != self.editor.cwd {
            return None;
        }
        let ui = theme().ui;
        let r = theme().radii;
        let mono = self.config.font.family.clone();
        let mut body = div().flex().flex_col().gap(px(6.0));
        let intro = if card.unknown {
            t!("assist.can_read", who = reader(self.ai_settings().provider))
        } else if card.receipt.is_some() {
            t!(
                "assist.according",
                who = self.ai_settings().provider.label()
            )
        } else {
            t!(
                "assist.deduced",
                files = coral_i18n::join(
                    &card
                        .sources
                        .iter()
                        .take(4)
                        .map(|s| s.to_string())
                        .collect::<Vec<_>>()
                )
            )
        };
        for (i, s) in card.steps.iter().enumerate() {
            let cmd = s.command.clone();
            let ran = self.assist.ran.contains(s.command.trim());
            body = body.child(
                div()
                    .id(("proj-step", i))
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(format!(
                        "{}, {}{}",
                        s.command,
                        s.note,
                        if ran { t!("assist.done") } else { "" }
                    )))
                    .aria_keyshortcuts(format!("Control+{}", i + 1))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(r.control))
                    .bg(rgb(ui.bg_base))
                    .border_1()
                    .border_color(rgb(ui.track))
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgba(ui.accent, 0.6)))
                    .child(
                        div()
                            .w(px(16.0))
                            .flex_none()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if ran {
                                ui.success_bright
                            } else {
                                ui.text_muted
                            }))
                            .child(if ran {
                                "✓".to_owned()
                            } else {
                                (i + 1).to_string()
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(mono.clone())
                            .text_size(px(13.0))
                            .text_color(rgb(ui.text_primary))
                            .child(s.command.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.0))
                            .text_color(rgb(ui.text_muted))
                            .child(s.note.clone()),
                    )
                    .on_click(cx.listener(move |v, _, _, cx| v.use_step(cmd.clone(), cx))),
            );
        }
        let mut extras = div().flex().flex_wrap().items_center().gap(px(6.0));
        if !card.extras.is_empty() {
            extras = extras.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(ui.text_muted))
                    .child(t!("assist.also")),
            );
            for (i, s) in card.extras.iter().enumerate().take(EXTRAS) {
                let cmd = s.command.clone();
                extras = extras.child(
                    div()
                        .id(("proj-extra", i))
                        .role(gpui::Role::Button)
                        .aria_label(SharedString::from(s.command.clone()))
                        .aria_keyshortcuts(format!("Control+{}", card.steps.len() + i + 1))
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(r.icon))
                        .border_1()
                        .border_color(rgb(ui.track))
                        .font_family(mono.clone())
                        .text_size(px(12.0))
                        .text_color(rgb(ui.text_body))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(ui.bg_raised)).text_color(rgb(ui.text_primary)))
                        .child(s.command.clone())
                        .on_click(cx.listener(move |v, _, _, cx| v.use_step(cmd.clone(), cx))),
                );
            }
        }
        let mut actions = div().flex().items_center().gap(px(8.0)).mt(px(4.0));
        if card.unknown {
            actions = actions.child(
                button_primary(
                    "proj-ask",
                    if card.loading {
                        t!("assist.reading_readme")
                    } else {
                        ask_label(self.ai_settings().provider)
                    },
                )
                .when(!card.loading, |d| {
                    d.on_click(cx.listener(|v, _, _, cx| v.ask_project(cx)))
                }),
            );
        }
        let why = match (&card.receipt, card.unknown) {
            (Some(rc), _) => receipt_line(rc),
            (None, true) => t!("assist.ask_readme").into(),
            (None, false) => t!(
                "assist.pick_step",
                keys = match card.steps.len() + card.extras.len().min(EXTRAS) {
                    0 | 1 => "⌃1".to_owned(),
                    n => t!("assist.keys", n = n.min(9)),
                }
            ),
        };
        actions = actions.child(div().flex_1()).child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(ui.text_muted))
                .child(why),
        );
        let error = card.error.clone().map(|e| {
            crate::a11y::announce(div().id("proj-error"), e.clone(), true)
                .text_size(px(12.5))
                .text_color(rgb(ui.danger))
                .child(e)
        });
        let card_box = div()
            .id("proj-card")
            .role(gpui::Role::Group)
            .aria_label(SharedString::from(format!("{}. {intro}", card.title)))
            .absolute()
            .left(px(16.0))
            .w(px(620.0))
            .max_w(self.layout.borrow().bounds.size.width - px(32.0))
            .occlude()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(16.0))
            .rounded(px(r.card))
            .bg(rgba(ui.bg_surface, 0.98))
            .border_1()
            .border_color(rgba(ui.accent, 0.55))
            .shadow_lg()
            .font_family(UI_FONT)
            .child(
                close_button("proj-close", t!("assist.close_project"))
                    .absolute()
                    .top(px(10.0))
                    .right(px(10.0))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.assist.card = None;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .pr(px(24.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(ui.text_primary))
                            .child(card.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(rgb(ui.text_muted))
                            .child(intro),
                    ),
            )
            .when(!card.steps.is_empty(), |d| d.child(body))
            .when(!card.extras.is_empty(), |d| d.child(extras))
            .children(error)
            .child(actions);
        Some(self.over_prompt(card_box, 260.0))
    }

    pub(super) fn assist_panel_view(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let panel = self.assist.panel.as_ref()?;
        if !self.editing() || self.find.is_some() || self.history_panel.is_some() {
            return None;
        }
        let ui = theme().ui;
        let r = theme().radii;
        let mono = self.config.font.family.clone();
        let (mark, mark_color, title, body, command, footer): (
            &str,
            Rgb,
            String,
            String,
            Option<String>,
            String,
        ) = match panel {
            Panel::Thinking { title, detail } => (
                "…",
                ui.accent,
                title.clone(),
                detail.clone(),
                None,
                t!("assist.esc_cancel").into(),
            ),
            Panel::Answer {
                title,
                body,
                command,
                footer,
                local,
            } => (
                if *local { "↳" } else { "✦" },
                if *local { ui.focus } else { ui.accent },
                title.clone(),
                body.clone(),
                command.clone(),
                t!("assist.footer_close", footer = footer),
            ),
            Panel::Setup => {
                let p = self.ai_settings().provider;
                (
                    "✦",
                    ui.warning,
                    t!("assist.connect_to", who = p.label()),
                    t!("assist.connect_text").into(),
                    None,
                    t!("assist.esc_close").into(),
                )
            }
            Panel::Preview { job, host, .. } => {
                let who = self.ai_settings().provider.label();
                let mut text = t!("assist.send_text", host = host);
                if job.prompt.hidden > 0 {
                    text.push(' ');
                    text.push_str(&tn!("assist.hid", job.prompt.hidden));
                }
                (
                    "✦",
                    ui.accent,
                    t!("assist.send_question", who = who),
                    text,
                    None,
                    t!("assist.send_footer").into(),
                )
            }
            Panel::Error { title, message } => (
                "!",
                ui.danger,
                title.clone(),
                message.clone(),
                None,
                t!("assist.esc_close").into(),
            ),
        };
        // ↩ answers the panel only while nothing is typed.
        let enter = self.editor.buf.is_empty();
        let ask = match panel {
            Panel::Setup => Some(
                div().flex().pt(px(6.0)).child(
                    button_primary(
                        "assist-connect",
                        if enter {
                            t!("assist.connect_enter")
                        } else {
                            t!("assist.connect")
                        },
                    )
                    .on_click(cx.listener(|v, _, _, cx| v.connect_ai(cx))),
                ),
            ),
            Panel::Preview { job, scroll, .. } => Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .pt(px(4.0))
                    .child(
                        div()
                            .id("assist-preview")
                            .role(gpui::Role::Document)
                            .aria_label(t!("assist.what_is_sent"))
                            .aria_value(job.prompt.text.clone())
                            .max_h(px(220.0))
                            .overflow_y_scroll()
                            .track_scroll(scroll)
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(r.control))
                            .bg(rgb(ui.bg_base))
                            .border_1()
                            .border_color(rgb(ui.track))
                            .font_family(mono.clone())
                            .text_size(px(12.0))
                            .line_height(px(17.0))
                            .text_color(rgb(ui.text_body))
                            .children(
                                job.prompt
                                    .text
                                    .lines()
                                    .map(|l| div().min_h(px(17.0)).child(l.to_owned())),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                button_primary(
                                    "assist-send",
                                    if enter {
                                        t!("assist.send_enter")
                                    } else {
                                        t!("assist.send")
                                    },
                                )
                                .on_click(cx.listener(|v, _, _, cx| v.send_previewed(false, cx))),
                            )
                            .child(
                                button_plain(
                                    "assist-always",
                                    if enter {
                                        t!("assist.always_enter")
                                    } else {
                                        t!("assist.always")
                                    },
                                )
                                .on_click(cx.listener(|v, _, _, cx| v.send_previewed(true, cx))),
                            )
                            .child(button_plain("assist-cancel", t!("assist.cancel")).on_click(
                                cx.listener(|v, _, _, cx| {
                                    v.close_panel(cx);
                                }),
                            )),
                    ),
            ),
            _ => None,
        };
        let room = if matches!(panel, Panel::Preview { .. }) {
            400.0
        } else {
            200.0
        };
        let copy = command.clone();
        // «Usar» when the command is not what the editor already has.
        let take = command
            .clone()
            .filter(|c| self.editing() && self.editor.buf.text() != c);
        let urgent = matches!(panel, Panel::Error { .. } | Panel::Setup);
        let mut spoken = format!(
            "{title}{} {body}",
            if title.ends_with(['?', '…', '.']) {
                ""
            } else {
                "."
            }
        );
        if let Some(c) = &command {
            spoken.push(' ');
            spoken.push_str(&t!("assist.spoken_command", command = c));
        }
        let panel_box = crate::a11y::announce(div().id("assist-panel"), spoken, urgent)
            .absolute()
            .left(px(16.0))
            .w(px(640.0))
            .max_w(self.layout.borrow().bounds.size.width - px(32.0))
            .occlude()
            .flex()
            .flex_col()
            .rounded(px(r.card))
            .bg(rgba(ui.bg_surface, 0.98))
            .border_1()
            .border_color(rgba(mark_color, 0.55))
            .shadow_lg()
            .font_family(UI_FONT)
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .p(px(14.0))
                    .child(
                        div()
                            .flex_none()
                            .size(px(22.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(rgba(mark_color, 0.16))
                            .text_color(rgb(mark_color))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::BOLD)
                            .child(mark),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(ui.text_primary))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .line_height(px(19.0))
                                    .text_color(rgb(ui.text_body))
                                    .child(body),
                            )
                            .when_some(command, |d, c| {
                                d.child(
                                    div()
                                        .mt(px(4.0))
                                        .px(px(10.0))
                                        .py(px(6.0))
                                        .rounded(px(r.control))
                                        .bg(rgb(ui.bg_base))
                                        .border_1()
                                        .border_color(rgb(ui.track))
                                        .font_family(mono)
                                        .text_size(px(13.0))
                                        .text_color(rgb(ui.text_primary))
                                        .child(c),
                                )
                            })
                            .children(ask),
                    )
                    .child(
                        close_button("assist-close", t!("assist.close_answer")).on_click(
                            cx.listener(|v, _, _, cx| {
                                v.close_panel(cx);
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    // Grows when a long footer wraps.
                    .min_h(px(30.0))
                    .px(px(14.0))
                    .py(px(5.0))
                    .border_t_1()
                    .border_color(rgb(ui.track))
                    .text_size(px(11.0))
                    .text_color(rgb(ui.text_muted))
                    .child(div().flex_1().min_w_0().child(footer))
                    .when_some(take, |d, c| {
                        d.child(
                            div()
                                .id("assist-use")
                                .role(gpui::Role::Button)
                                .aria_label(t!("assist.use_command"))
                                .flex_none()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(r.icon))
                                .text_color(rgb(ui.accent_fg))
                                .hover(|s| s.bg(rgb(ui.bg_raised)))
                                .child(if enter {
                                    t!("assist.use_enter")
                                } else {
                                    t!("assist.use")
                                })
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.use_step(c.clone(), cx);
                                })),
                        )
                    })
                    .when_some(copy, |d, c| {
                        d.child(
                            div()
                                .id("assist-copy")
                                .role(gpui::Role::Button)
                                .aria_label(t!("assist.copy_command"))
                                .flex_none()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(r.icon))
                                .text_color(rgb(ui.text_body))
                                .hover(|s| s.bg(rgb(ui.bg_raised)).text_color(rgb(ui.text_primary)))
                                .child(t!("assist.copy"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(c.clone()));
                                })),
                        )
                    }),
            );
        Some(self.over_prompt(panel_box, room))
    }

    /// Works out whether the red underline needs its note, and on which side
    /// of the prompt it fits. Waits for a pause while the word is typed.
    pub(super) fn update_problem(&mut self) {
        self.problem = None;
        self.problem_below = None;
        if !self.editing()
            || self.find.is_some()
            || self.history_panel.is_some()
            || self.editor.menu.is_some()
            || self.editor.buf.text().starts_with('#')
        {
            return;
        }
        let Some(p) = self.editor.problem() else {
            return;
        };
        let here =
            p.range.start <= self.editor.buf.cursor() && self.editor.buf.cursor() <= p.range.end;
        if here && self.typed_at.elapsed() < super::TYPING_PAUSE {
            return;
        }
        let rows = self.snapshot.as_ref().map_or(0, |s| s.rows);
        let last = self
            .editor_paint
            .as_ref()
            .and_then(|e| e.rows.iter().map(|r| r.0).max())
            .unwrap_or(self.editor_anchor.1);
        self.problem_below = Some(last + 2 < rows);
        self.problem = Some(p);
    }

    /// «No encuentro el comando «dcoker» · ¿Quisiste decir docker? ⌥⇥».
    pub(super) fn problem_view(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = self.problem.as_ref()?;
        let below = self.problem_below?;
        let paint = self.editor_paint.as_ref()?;
        let ui = theme().ui;
        let l = *self.layout.borrow();
        let rows = paint.rows.iter().map(|r| r.0);
        let col = paint
            .hits
            .iter()
            .find(|h| h.2 >= p.range.start)
            .map_or(0, |h| h.0);
        let (x, first) = self.cell_pos(col, rows.clone().min().unwrap_or(0));
        let (_, last) = self.cell_pos(0, rows.max().unwrap_or(0));
        // A long command far to the right still leaves room for the note.
        let x = (x - px(8.0))
            .min(l.bounds.size.width - px(420.0))
            .max(px(8.0));
        Some(
            div()
                .absolute()
                .left(x)
                .map(|d| {
                    if below {
                        d.top(last + l.cell_h + px(4.0))
                    } else {
                        d.bottom(l.bounds.size.height - first + px(4.0))
                    }
                })
                .max_w(l.bounds.size.width - x - px(8.0))
                .occlude()
                .flex()
                .items_center()
                .gap(px(8.0))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(theme().radii.icon))
                .bg(rgba(ui.bg_raised, 0.98))
                .border_1()
                .border_color(rgba(ui.danger, 0.4))
                .font_family(UI_FONT)
                .text_size(px(12.0))
                .text_color(rgb(ui.text_body))
                .child(div().min_w_0().truncate().child(p.text.clone()))
                .when_some(p.fix.clone(), |d, fix| {
                    d.child(
                        div()
                            .id("fix-command")
                            .role(gpui::Role::Button)
                            .aria_label(SharedString::from(t!("assist.change_to", fix = fix)))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child(t!("assist.did_you_mean"))
                            .child(
                                div()
                                    .flex()
                                    .child(
                                        div()
                                            .font_family(self.config.font.family.clone())
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(ui.accent_fg))
                                            .child(fix),
                                    )
                                    .child("?"),
                            )
                            .child(crate::workspace::kbd("⌥⇥"))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.editor.apply_fix();
                                v.editor_touched();
                                cx.notify();
                            })),
                    )
                }),
        )
    }

    /// «→ aceptar · siguiente paso del proyecto» next to an empty prompt
    /// that shows a grey hint.
    pub(super) fn next_hint_view(&self) -> Option<gpui::Div> {
        let source = self.assist.next_source?;
        if self.assist_hidden() || !self.editor.buf.is_empty() || self.editor.next.is_none() {
            return None;
        }
        let ui = theme().ui;
        let (_, y) = self.cell_pos(0, self.editor_anchor.1);
        let l = *self.layout.borrow();
        Some(
            div()
                .absolute()
                .top(y)
                .h(l.cell_h)
                .right(px(18.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .font_family(UI_FONT)
                .text_size(px(11.5))
                .text_color(rgb(ui.text_muted))
                .child(
                    div()
                        .px(px(5.0))
                        .rounded(px(theme().radii.icon))
                        .border_1()
                        .border_color(rgb(ui.track))
                        .text_color(rgb(ui.text_body))
                        .child("→"),
                )
                .child(t!("assist.accept", source = coral_i18n::text(source))),
        )
    }
}

/// The ✕ of a card.
fn close_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    let ui = theme().ui;
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(22.0))
        .rounded(px(theme().radii.icon))
        .cursor_pointer()
        .text_size(px(12.0))
        .text_color(rgb(ui.text_muted))
        .hover(|s| s.bg(rgb(ui.bg_raised)).text_color(rgb(ui.text_primary)))
        .child("✕")
}

fn button_plain(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    let ui = theme().ui;
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.trim_end_matches(['⇧', '↩', ' ']))
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(theme().radii.control))
        .text_color(rgb(ui.text_body))
        .text_size(px(13.0))
        .cursor_pointer()
        .hover(|d| d.bg(rgb(ui.bg_raised)))
        .child(label)
}

fn button_primary(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    let ui = theme().ui;
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.trim_end_matches(['↩', ' ']))
        .px(px(12.0))
        .py(px(5.0))
        .rounded(px(theme().radii.control))
        .bg(rgb(ui.accent))
        .text_color(rgb(ui.on_accent))
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|d| d.opacity(0.9))
        .child(label)
}

/// «Claude Haiku · enviado: tu petición, la carpeta · 1 secreto oculto ·
/// 0,001 $ (este mes 0,12 $)».
fn receipt_line(r: &Receipt) -> String {
    let model = model_name(&r.model);
    let mut s = t!(
        "assist.receipt",
        model = model,
        sent = coral_i18n::join(&r.sent)
    );
    if r.hidden > 0 {
        s.push_str(" · ");
        s.push_str(&tn!("assist.receipt_hidden", r.hidden));
    }
    s.push_str(" · ");
    s.push_str(&t!(
        "assist.receipt_cost",
        cost = coral_ai::usd(r.cost_usd),
        month = coral_ai::usd(r.month_usd)
    ));
    s
}

/// Who reads: «Claude está leyendo…», «La IA está leyendo…».
fn reader(p: coral_ai::Provider) -> String {
    let l = p.label();
    let mut c = l.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

fn ask_label(p: coral_ai::Provider) -> &'static str {
    use coral_ai::Provider::*;
    match p {
        Anthropic => t!("assist.ask_claude"),
        OpenAi => t!("assist.ask_openai"),
        Gemini => t!("assist.ask_gemini"),
        Compatible => t!("assist.ask_ai"),
        Ollama => t!("assist.ask_ollama"),
    }
}

/// Commands sent as context, at most.
const RECENT: usize = 8;

/// Whether the command ran inside a folder the AI must not see.
fn ran_in_excluded(b: &BlockInfo, settings: &coral_ai::Settings) -> bool {
    b.cwd
        .as_deref()
        .is_some_and(|d| coral_ai::is_excluded(settings, Path::new(&file_url_path(d))))
}

/// The last commands of the pane, newest last, without those that ran in an
/// excluded folder or went into one. If folders are excluded, a command whose
/// folder is unknown stays out too.
fn recent_commands(blocks: &[BlockInfo], settings: &coral_ai::Settings) -> Vec<String> {
    let private = |b: &BlockInfo| {
        ran_in_excluded(b, settings) || (b.cwd.is_none() && !settings.excluded_dirs.is_empty())
    };
    let mut recent: Vec<String> = blocks
        .iter()
        .enumerate()
        .rev()
        .filter(|(i, b)| {
            !b.command.trim().is_empty()
                && !private(b)
                && !blocks
                    .get(i + 1)
                    .is_some_and(|next| ran_in_excluded(next, settings))
        })
        .take(RECENT)
        .map(|(_, b)| b.command.clone())
        .collect();
    recent.reverse();
    recent
}

/// What an AI request was for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Ask {
    /// `# …` at the prompt.
    Question,
    /// «Explicar» on a failed command.
    Explain,
    /// How to start the project in this folder.
    Project(PathBuf),
}

/// The explanation, plus where the command went: `placed` is whether it is
/// in the editor, `None` when there is no command.
fn answer_body(explanation: &str, ask: &Ask, placed: Option<bool>) -> String {
    let next = match (placed, ask) {
        (None, _) => return explanation.to_owned(),
        (Some(true), Ask::Question | Ask::Project(_)) => {
            t!("assist.review")
        }
        (Some(true), Ask::Explain) => t!("assist.fix_ready"),
        (Some(false), _) => {
            t!("assist.untouched")
        }
    };
    format!("{explanation} {next}")
}

/// `claude-haiku-5-5` → «Claude Haiku 5.5»; other providers' ids stay as
/// they are.
fn model_name(id: &str) -> String {
    let Some(rest) = id.strip_prefix("claude-") else {
        return id.to_owned();
    };
    let mut parts = rest.split('-');
    let family = parts.next().unwrap_or("");
    let version: Vec<&str> = parts
        .take_while(|p| p.len() <= 2 && p.chars().all(|c| c.is_ascii_digit()))
        .collect();
    let mut f = family.chars();
    let family = f
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + f.as_str())
        .unwrap_or_default();
    if version.is_empty() {
        format!("Claude {family}")
    } else {
        format!("Claude {family} {}", version.join("."))
    }
}

pub(super) fn one_line(s: &str, max: usize) -> String {
    let first = s.lines().next().unwrap_or("");
    if first.chars().count() > max {
        format!("{}…", first.chars().take(max - 1).collect::<String>())
    } else {
        first.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_names_read_well() {
        assert_eq!(model_name("claude-haiku-5-5"), "Claude Haiku 5.5");
        assert_eq!(model_name("claude-sonnet-5-5"), "Claude Sonnet 5.5");
        assert_eq!(model_name("claude-opus-4-8"), "Claude Opus 4.8");
        assert_eq!(model_name("gpt-6-luna"), "gpt-6-luna");
    }

    fn ran(command: &str, cwd: Option<&str>) -> BlockInfo {
        BlockInfo {
            id: 1,
            command: command.into(),
            cwd: cwd.map(|d| format!("file://mac.local{d}")),
            prompt_row: 0,
            output_row: Some(1),
            end_row: Some(2),
            exit: Some(1),
            duration: None,
            started_at: None,
        }
    }

    #[test]
    fn commands_of_excluded_folders_are_not_context() {
        let excluding = |dirs: &[&str]| coral_ai::Settings {
            excluded_dirs: dirs.iter().map(|d| (*d).to_owned()).collect(),
            ..Default::default()
        };
        let blocks = [
            ran("git status", Some("/work/open")),
            ran("cd ../client%20x", Some("/work/open")),
            ran("./deploy acme", Some("/work/client%20x/app")),
            ran("cd ../../open", Some("/work/client%20x/app")),
            ran("who knows", None),
            ran("npm test", Some("/work/open")),
        ];
        let secret = excluding(&["/work/client x"]);
        assert_eq!(
            recent_commands(&blocks, &secret),
            ["git status", "npm test"]
        );
        assert!(ran_in_excluded(&blocks[2], &secret));
        assert!(!ran_in_excluded(&blocks[5], &secret));
        // Nothing excluded: all of them, as before.
        assert_eq!(recent_commands(&blocks, &excluding(&[])).len(), 6);
    }

    #[test]
    fn hidden_commands_do_not_use_up_the_context() {
        let settings = coral_ai::Settings {
            excluded_dirs: vec!["/secret".into()],
            ..Default::default()
        };
        let mut blocks: Vec<_> = (0..10)
            .map(|i| ran(&format!("echo {i}"), Some("/open")))
            .collect();
        blocks.extend((0..10).map(|_| ran("private", Some("/secret"))));
        let recent = recent_commands(&blocks, &settings);
        // «echo 9» is the one that went into the folder.
        assert_eq!(recent.len(), RECENT);
        assert_eq!(recent.first().unwrap(), "echo 1");
        assert_eq!(recent.last().unwrap(), "echo 8");
    }

    #[test]
    fn answers_say_where_the_command_went() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        assert_eq!(answer_body("Es así.", &Ask::Explain, None), "Es así.");
        let placed = answer_body("Falta un permiso.", &Ask::Explain, Some(true));
        assert!(placed.ends_with("El arreglo ya está en el editor: revísalo y pulsa ↩."));
        let kept = answer_body("Falta un permiso.", &Ask::Explain, Some(false));
        assert!(kept.contains("No he tocado") && kept.contains("«Usar»"));
    }

    #[test]
    fn receipts_say_what_was_sent() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        let r = Receipt {
            model: "claude-haiku-5-5".into(),
            cost_usd: 0.0004,
            month_usd: 0.12,
            hidden: 2,
            sent: vec!["tu petición".into(), "la carpeta".into()],
        };
        assert_eq!(
            receipt_line(&r),
            "Claude Haiku 5.5 · enviado: tu petición y la carpeta · 2 secretos ocultos · 0,000 $ (este mes 0,12 $)"
        );
    }
}
