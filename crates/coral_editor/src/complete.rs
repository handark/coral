//! Tab completion: works out what is being typed at the cursor and offers
//! commands, paths, git branches, package.json scripts, Makefile targets,
//! docker compose services, SSH hosts and common subcommands.

use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::fuzzy;
use crate::lex::{CommandSet, expand_tilde, lex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandKind {
    Command,
    Subcommand,
    Flag,
    File,
    Dir,
    Branch,
    Tag,
    Script,
    Target,
    Host,
    Service,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// Text that replaces the word, already shell-escaped.
    pub value: String,
    /// What the menu shows.
    pub label: String,
    pub kind: CandKind,
    pub detail: String,
    /// Chars of `label` that matched what was typed, to highlight them.
    pub matched: Vec<usize>,
}

impl Candidate {
    fn new(label: impl Into<String>, kind: CandKind, detail: impl Into<String>) -> Self {
        let label = label.into();
        Self {
            value: escape(&label),
            label,
            kind,
            detail: detail.into(),
            matched: Vec::new(),
        }
    }

    /// A space follows, unless it is a folder you will keep typing into.
    pub fn adds_space(&self) -> bool {
        self.kind != CandKind::Dir && !self.value.ends_with('=')
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Completion {
    /// Byte range of the buffer that a candidate replaces.
    pub range: Range<usize>,
    pub items: Vec<Candidate>,
}

impl Completion {
    /// What every candidate starts with, beyond what is typed: Tab inserts
    /// it straight away, like zsh.
    pub fn common_prefix(&self) -> Option<String> {
        let first = &self.items.first()?.value;
        let mut len = first.len();
        for c in &self.items[1..] {
            len = len.min(
                first
                    .char_indices()
                    .zip(c.value.chars())
                    .find(|((_, a), b)| a != b)
                    .map_or(first.len().min(c.value.len()), |((i, _), _)| i),
            );
        }
        while !first.is_char_boundary(len) {
            len -= 1;
        }
        Some(first[..len].to_owned())
    }
}

const SPECIAL: &str = " '\"\\$&;|<>()*?[]#!{}`";

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if SPECIAL.contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

pub struct Context<'a> {
    pub cwd: &'a Path,
    pub commands: &'a CommandSet,
    pub home: Option<PathBuf>,
}

const MAX_ITEMS: usize = 200;

pub fn complete(text: &str, cursor: usize, ctx: &Context) -> Completion {
    // Lex what is before the cursor with a placeholder so an empty word at
    // the cursor still gets a position.
    let probe = format!("{}\u{1}", &text[..cursor]);
    let lexed = lex(&probe, ctx.commands, ctx.cwd);
    let Some(word) = lexed
        .words
        .iter()
        .rev()
        .find(|w| w.range.end == probe.len())
    else {
        return Completion::default();
    };
    let typed: String = word.text.trim_end_matches('\u{1}').to_owned();
    let start = word.range.start;
    // The word may continue after the cursor.
    let end = text[cursor..]
        .find(|c: char| c.is_whitespace() || "|&;<>()".contains(c))
        .map_or(text.len(), |j| cursor + j);
    let args: Vec<&str> = lexed.words[word.command_start..]
        .iter()
        .take_while(|w| w.range.end < probe.len())
        .map(|w| w.text.as_str())
        .collect();
    let index = word.index;

    let path_like = typed.contains('/') || typed.starts_with('.') || typed.starts_with('~');
    let mut items = if ctx.commands.is_remote() {
        // Over ssh only the remote shell's commands are known; its files
        // are not on this disk.
        if index == 0 && !path_like {
            commands(ctx)
        } else {
            Vec::new()
        }
    } else if index == 0 {
        if typed.contains('/') || typed.starts_with('.') || typed.starts_with('~') {
            paths(&typed, ctx, PathFilter::All)
        } else {
            commands(ctx)
        }
    } else {
        for_args(&args, &typed, ctx)
    };

    // Paths are filtered by their own folder; match on the last segment.
    let needle = match typed.rfind('/') {
        Some(i)
            if items
                .iter()
                .all(|c| matches!(c.kind, CandKind::File | CandKind::Dir)) =>
        {
            &typed[i + 1..]
        }
        _ => typed.as_str(),
    };
    let mut scored: Vec<(i32, Candidate)> = items
        .drain(..)
        .filter_map(|mut c| {
            let hay = match c.kind {
                CandKind::File | CandKind::Dir => {
                    let l = c.label.trim_end_matches('/');
                    l.rsplit('/').next().unwrap_or(l).to_owned()
                }
                _ => c.label.clone(),
            };
            let (s, m) = fuzzy::score(&hay, needle)?;
            let offset = c.label.trim_end_matches('/').chars().count() - hay.chars().count();
            c.matched = m.into_iter().map(|i| i + offset).collect();
            Some((s, c))
        })
        .collect();
    // Equal scores: short command names first (`git` before `gitk`),
    // everything else alphabetically.
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| {
            if a.1.kind == CandKind::Command && b.1.kind == CandKind::Command {
                a.1.label
                    .len()
                    .cmp(&b.1.label.len())
                    .then_with(|| a.1.label.cmp(&b.1.label))
            } else {
                a.1.label.cmp(&b.1.label)
            }
        })
    });
    scored.dedup_by(|a, b| a.1.value == b.1.value);
    // Like zsh: when some options start with what was typed, the loose
    // matches only get in the way.
    if scored.iter().any(|(s, _)| *s >= 1000) {
        scored.retain(|(s, _)| *s >= 1000);
    }
    scored.truncate(MAX_ITEMS);
    Completion {
        range: start..end,
        items: scored.into_iter().map(|(_, c)| c).collect(),
    }
}

fn commands(ctx: &Context) -> Vec<Candidate> {
    ctx.commands
        .names()
        .filter(|n| !n.starts_with('_'))
        .map(|n| Candidate::new(n, CandKind::Command, ""))
        .collect()
}

fn for_args(args: &[&str], typed: &str, ctx: &Context) -> Vec<Candidate> {
    let cmd = args.first().copied().unwrap_or("");
    let cmd = cmd.rsplit('/').next().unwrap_or(cmd);
    let sub = args.get(1).copied();
    let n = args.len(); // index of the word being completed
    match cmd {
        "cd" | "pushd" | "rmdir" | "z" => paths(typed, ctx, PathFilter::Dirs),
        "git" if n == 1 => subcommands(GIT_SUBCOMMANDS),
        "git" => {
            let sub = sub.unwrap_or("");
            match sub {
                "checkout" | "switch" | "merge" | "rebase" | "branch" | "log" | "cherry-pick"
                | "reset" | "show" | "diff" | "pull" | "push" | "revert" | "worktree" => {
                    let mut v = git_refs(ctx.cwd);
                    if matches!(sub, "checkout" | "diff" | "reset" | "log" | "show") {
                        v.extend(paths(typed, ctx, PathFilter::All));
                    }
                    if typed.starts_with('-') {
                        v.extend(git_flags(sub));
                    }
                    v
                }
                _ if typed.starts_with('-') => git_flags(sub),
                _ => paths(typed, ctx, PathFilter::All),
            }
        }
        "npm" | "pnpm" | "yarn" | "bun" => {
            let mut v = Vec::new();
            if n == 1 {
                v.extend(subcommands(match cmd {
                    "npm" => NPM_SUBCOMMANDS,
                    "yarn" => YARN_SUBCOMMANDS,
                    "bun" => BUN_SUBCOMMANDS,
                    _ => PNPM_SUBCOMMANDS,
                }));
                if cmd != "npm" {
                    v.extend(package_scripts(ctx.cwd));
                }
            } else if matches!(sub, Some("run" | "run-script")) && n == 2 {
                v.extend(package_scripts(ctx.cwd));
            } else {
                v.extend(paths(typed, ctx, PathFilter::All));
            }
            v
        }
        "make" | "gmake" => make_targets(ctx.cwd),
        "ssh" | "mosh" | "sftp" => ssh_hosts(ctx),
        "scp" | "rsync" => {
            let mut v = paths(typed, ctx, PathFilter::All);
            if !typed.contains('/') {
                v.extend(ssh_hosts(ctx).into_iter().map(|mut c| {
                    c.value.push(':');
                    c.label.push(':');
                    c.kind = CandKind::Host;
                    c
                }));
            }
            v
        }
        "docker" if n == 1 => subcommands(DOCKER_SUBCOMMANDS),
        "docker" if sub == Some("compose") && n == 2 => subcommands(COMPOSE_SUBCOMMANDS),
        "docker" if sub == Some("compose") => compose_services(ctx.cwd),
        "docker-compose" if n == 1 => subcommands(COMPOSE_SUBCOMMANDS),
        "docker-compose" => compose_services(ctx.cwd),
        "cargo" if n == 1 => subcommands(CARGO_SUBCOMMANDS),
        "sudo" | "nohup" | "time" | "exec" | "env" | "watch" if n == 1 => commands(ctx),
        "kill" | "man" | "which" | "type" | "where"
            if cmd == "which" || cmd == "type" || cmd == "where" =>
        {
            commands(ctx)
        }
        _ => paths(typed, ctx, PathFilter::All),
    }
}

/// Each name with the catalog's name for its description.
fn subcommands(list: &[(&str, &'static str)]) -> Vec<Candidate> {
    list.iter()
        .map(|(n, d)| Candidate::new(*n, CandKind::Subcommand, coral_i18n::text(d)))
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathFilter {
    All,
    Dirs,
}

fn paths(typed: &str, ctx: &Context, filter: PathFilter) -> Vec<Candidate> {
    let (dir_part, name_part) = match typed.rfind('/') {
        Some(i) => (&typed[..=i], &typed[i + 1..]),
        None => ("", typed),
    };
    let dir = if dir_part.is_empty() {
        ctx.cwd.to_path_buf()
    } else {
        let p = expand_tilde(dir_part);
        if p.is_absolute() { p } else { ctx.cwd.join(p) }
    };
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let show_hidden = name_part.starts_with('.');
    let mut out = Vec::new();
    for e in rd.flatten().take(5000) {
        let Some(name) = e.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') && !show_hidden {
            continue;
        }
        // Follow symlinks to tell folders apart.
        let is_dir = std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir());
        if filter == PathFilter::Dirs && !is_dir {
            continue;
        }
        let label = format!("{dir_part}{name}{}", if is_dir { "/" } else { "" });
        let value = format!(
            "{dir_part}{}{}",
            escape(&name),
            if is_dir { "/" } else { "" }
        );
        out.push(Candidate {
            value,
            label,
            kind: if is_dir {
                CandKind::Dir
            } else {
                CandKind::File
            },
            detail: String::new(),
            matched: Vec::new(),
        });
    }
    out
}

/// The repository's `.git` folder that holds refs, following worktrees.
pub fn git_common_dir(cwd: &Path) -> Option<PathBuf> {
    let mut dir = Some(cwd);
    while let Some(d) = dir {
        let dot = d.join(".git");
        if dot.is_dir() {
            return Some(dot);
        }
        if dot.is_file() {
            let s = std::fs::read_to_string(&dot).ok()?;
            let gd = s.trim().strip_prefix("gitdir:")?.trim();
            let gd = if Path::new(gd).is_absolute() {
                PathBuf::from(gd)
            } else {
                d.join(gd)
            };
            return Some(match std::fs::read_to_string(gd.join("commondir")) {
                Ok(c) => gd.join(c.trim()),
                Err(_) => gd,
            });
        }
        dir = d.parent();
    }
    None
}

fn read_refs(base: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(base) else {
        return;
    };
    for e in rd.flatten() {
        let Some(name) = e.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let full = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if e.path().is_dir() {
            read_refs(&e.path(), &full, out);
        } else {
            out.push(full);
        }
    }
}

pub fn git_refs(cwd: &Path) -> Vec<Candidate> {
    let Some(git) = git_common_dir(cwd) else {
        return Vec::new();
    };
    let mut heads = Vec::new();
    let mut tags = Vec::new();
    let mut remotes = Vec::new();
    read_refs(&git.join("refs/heads"), "", &mut heads);
    read_refs(&git.join("refs/tags"), "", &mut tags);
    read_refs(&git.join("refs/remotes"), "", &mut remotes);
    if let Ok(packed) = std::fs::read_to_string(git.join("packed-refs")) {
        for line in packed.lines() {
            let Some((_, r)) = line.split_once(' ') else {
                continue;
            };
            if let Some(h) = r.strip_prefix("refs/heads/") {
                heads.push(h.to_owned());
            } else if let Some(t) = r.strip_prefix("refs/tags/") {
                tags.push(t.to_owned());
            } else if let Some(t) = r.strip_prefix("refs/remotes/") {
                remotes.push(t.to_owned());
            }
        }
    }
    let mut out: Vec<Candidate> = heads
        .iter()
        .map(|h| Candidate::new(h, CandKind::Branch, "rama"))
        .collect();
    for r in remotes.iter().filter(|r| !r.ends_with("/HEAD")) {
        // A remote branch you don't have yet can be checked out by name.
        if let Some((_, name)) = r.split_once('/')
            && !heads.iter().any(|h| h == name)
        {
            out.push(Candidate::new(
                name,
                CandKind::Branch,
                format!("remota · {r}"),
            ));
        }
    }
    out.extend(
        tags.iter()
            .map(|t| Candidate::new(t, CandKind::Tag, "etiqueta")),
    );
    out
}

fn find_up(cwd: &Path, name: &str) -> Option<PathBuf> {
    cwd.ancestors().map(|d| d.join(name)).find(|p| p.is_file())
}

pub fn package_scripts(cwd: &Path) -> Vec<Candidate> {
    let Some(path) = find_up(cwd, "package.json") else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(scripts) = json.get("scripts").and_then(|s| s.as_object()) else {
        return Vec::new();
    };
    scripts
        .iter()
        .map(|(k, v)| Candidate::new(k, CandKind::Script, v.as_str().unwrap_or("")))
        .collect()
}

pub fn make_targets(cwd: &Path) -> Vec<Candidate> {
    let Ok(text) = ["GNUmakefile", "makefile", "Makefile"]
        .iter()
        .find_map(|n| std::fs::read_to_string(cwd.join(n)).ok())
        .ok_or(())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut comment = String::new();
    for line in text.lines() {
        if let Some(c) = line.strip_prefix('#') {
            comment = c.trim_start_matches('#').trim().to_owned();
            continue;
        }
        if line.starts_with(['\t', ' ', '.']) || line.contains(":=") || line.contains("?=") {
            comment.clear();
            continue;
        }
        if let Some((targets, rest)) = line.split_once(':')
            && !rest.starts_with('=')
        {
            // `build: ## Builds it` is a common way to document targets.
            let doc = rest.split_once("##").map(|(_, d)| d.trim().to_owned());
            for t in targets
                .split_whitespace()
                .filter(|t| !t.contains(['%', '$']))
            {
                out.push(Candidate::new(
                    t,
                    CandKind::Target,
                    doc.clone().unwrap_or_else(|| comment.clone()),
                ));
            }
        }
        comment.clear();
    }
    out
}

pub fn ssh_hosts(ctx: &Context) -> Vec<Candidate> {
    let Some(home) = &ctx.home else {
        return Vec::new();
    };
    config_hosts(&home.join(".ssh/config"), home)
}

/// The named hosts of an ssh config file (and the files it includes), with
/// their `HostName` as detail. Patterns like `*.example.com` are left out.
pub fn config_hosts(file: &Path, home: &Path) -> Vec<Candidate> {
    let mut out = Vec::new();
    read_ssh_config(file, home, &mut out, 0);
    out
}

fn read_ssh_config(path: &Path, home: &Path, out: &mut Vec<Candidate>, depth: u8) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let mut last: Vec<usize> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let (key, value) = line
            .split_once(|c: char| c.is_whitespace() || c == '=')
            .map_or((line, ""), |(k, v)| (k, v.trim()));
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                last.clear();
                for h in value
                    .split_whitespace()
                    .filter(|h| !h.contains(['*', '?', '!']))
                {
                    last.push(out.len());
                    out.push(Candidate::new(h, CandKind::Host, ""));
                }
            }
            "hostname" => {
                for &i in &last {
                    out[i].detail = value.to_owned();
                }
            }
            "include" if depth < 3 => {
                for inc in value.split_whitespace() {
                    let p = expand_tilde(inc);
                    let p = if p.is_absolute() {
                        p
                    } else {
                        home.join(".ssh").join(p)
                    };
                    read_ssh_config(&p, home, out, depth + 1);
                }
            }
            _ => {}
        }
    }
}

pub fn compose_services(cwd: &Path) -> Vec<Candidate> {
    let Some(text) = [
        "compose.yaml",
        "compose.yml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ]
    .iter()
    .find_map(|n| std::fs::read_to_string(cwd.join(n)).ok()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut in_services = false;
    let mut indent: Option<usize> = None;
    for line in text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let lead = line.len() - line.trim_start().len();
        if lead == 0 {
            in_services = line.trim_end() == "services:";
            indent = None;
            continue;
        }
        if !in_services {
            continue;
        }
        let ind = *indent.get_or_insert(lead);
        if lead == ind
            && let Some(name) = line.trim().strip_suffix(':')
        {
            out.push(Candidate::new(
                name.trim_matches(['"', '\'']),
                CandKind::Service,
                coral_i18n::t!("complete.service"),
            ));
        }
    }
    out
}

fn git_flags(sub: &str) -> Vec<Candidate> {
    let flags: &[(&str, &'static str)] = match sub {
        "commit" => &[
            ("--amend", "complete.git_commit.amend"),
            ("-m", "complete.git_commit.message"),
            ("--no-edit", "complete.git_commit.no_edit"),
            ("-a", "complete.git_commit.all"),
            ("--fixup", "complete.git_commit.fixup"),
        ],
        "push" => &[
            ("--force-with-lease", "complete.git_push.lease"),
            ("-u", "complete.git_push.upstream"),
            ("--tags", "complete.git_push.tags"),
        ],
        "pull" => &[
            ("--rebase", "complete.git_pull.rebase"),
            ("--ff-only", "complete.git_pull.ff_only"),
        ],
        "log" => &[
            ("--oneline", "complete.git_log.oneline"),
            ("--graph", "complete.git_log.graph"),
            ("-p", "complete.git_log.patch"),
            ("--stat", "complete.git_log.stat"),
        ],
        "checkout" | "switch" => &[
            ("-b", "complete.git_checkout.create"),
            ("-c", "complete.git_checkout.create"),
            ("--", "complete.git_checkout.files"),
        ],
        "branch" => &[
            ("-d", "complete.git_branch.delete"),
            ("-D", "complete.git_branch.force_delete"),
            ("-a", "complete.git_branch.all"),
            ("-m", "complete.git_branch.rename"),
        ],
        "reset" => &[
            ("--hard", "complete.git_reset.hard"),
            ("--soft", "complete.git_reset.soft"),
        ],
        "stash" => &[("-u", "complete.git_stash.untracked")],
        "rebase" => &[
            ("-i", "complete.git_rebase.interactive"),
            ("--continue", "complete.git_rebase.continue"),
            ("--abort", "complete.git_rebase.abort"),
        ],
        "diff" => &[
            ("--staged", "complete.git_diff.staged"),
            ("--stat", "complete.git_diff.stat"),
        ],
        _ => &[],
    };
    flags
        .iter()
        .map(|(f, d)| Candidate::new(*f, CandKind::Flag, coral_i18n::text(d)))
        .collect()
}

const GIT_SUBCOMMANDS: &[(&str, &str)] = &[
    ("status", "complete.git.status"),
    ("add", "complete.git.add"),
    ("commit", "complete.git.commit"),
    ("push", "complete.git.push"),
    ("pull", "complete.git.pull"),
    ("fetch", "complete.git.fetch"),
    ("checkout", "complete.git.checkout"),
    ("switch", "complete.git.switch"),
    ("branch", "complete.git.branch"),
    ("merge", "complete.git.merge"),
    ("rebase", "complete.git.rebase"),
    ("log", "complete.git.log"),
    ("diff", "complete.git.diff"),
    ("stash", "complete.git.stash"),
    ("restore", "complete.git.restore"),
    ("reset", "complete.git.reset"),
    ("clone", "complete.git.clone"),
    ("init", "complete.git.init"),
    ("remote", "complete.git.remote"),
    ("tag", "complete.git.tag"),
    ("show", "complete.git.show"),
    ("cherry-pick", "complete.git.cherry_pick"),
    ("revert", "complete.git.revert"),
    ("worktree", "complete.git.worktree"),
    ("rm", "complete.git.rm"),
    ("mv", "complete.git.mv"),
    ("blame", "complete.git.blame"),
];

const NPM_SUBCOMMANDS: &[(&str, &str)] = &[
    ("run", "complete.node.run"),
    ("install", "complete.node.install"),
    ("ci", "complete.node.ci"),
    ("test", "complete.node.test"),
    ("start", "complete.node.start"),
    ("uninstall", "complete.node.remove"),
    ("update", "complete.node.update"),
    ("outdated", "complete.node.outdated"),
    ("init", "complete.node.init"),
    ("publish", "complete.node.publish"),
    ("exec", "complete.node.exec"),
    ("audit", "complete.node.audit"),
    ("ls", "complete.node.list"),
];
const PNPM_SUBCOMMANDS: &[(&str, &str)] = &[
    ("run", "complete.node.run"),
    ("install", "complete.node.install"),
    ("add", "complete.node.add"),
    ("remove", "complete.node.remove"),
    ("dlx", "complete.node.dlx"),
    ("exec", "complete.node.exec"),
    ("update", "complete.node.update"),
];
const YARN_SUBCOMMANDS: &[(&str, &str)] = &[
    ("run", "complete.node.run"),
    ("install", "complete.node.install"),
    ("add", "complete.node.add"),
    ("remove", "complete.node.remove"),
    ("dlx", "complete.node.dlx"),
];
const BUN_SUBCOMMANDS: &[(&str, &str)] = &[
    ("run", "complete.node.run"),
    ("install", "complete.node.install"),
    ("add", "complete.node.add"),
    ("remove", "complete.node.remove"),
    ("x", "complete.node.dlx"),
    ("test", "complete.node.test"),
];
const DOCKER_SUBCOMMANDS: &[(&str, &str)] = &[
    ("compose", "complete.docker.compose"),
    ("ps", "complete.docker.ps"),
    ("run", "complete.docker.run"),
    ("exec", "complete.docker.exec"),
    ("build", "complete.docker.build"),
    ("images", "complete.docker.images"),
    ("logs", "complete.docker.logs"),
    ("stop", "complete.docker.stop"),
    ("rm", "complete.docker.rm"),
    ("pull", "complete.docker.pull"),
];
const COMPOSE_SUBCOMMANDS: &[(&str, &str)] = &[
    ("up", "complete.compose.up"),
    ("down", "complete.compose.down"),
    ("logs", "complete.compose.logs"),
    ("ps", "complete.compose.ps"),
    ("build", "complete.compose.build"),
    ("exec", "complete.compose.exec"),
    ("restart", "complete.compose.restart"),
    ("pull", "complete.compose.pull"),
];
const CARGO_SUBCOMMANDS: &[(&str, &str)] = &[
    ("build", "complete.cargo.build"),
    ("run", "complete.cargo.run"),
    ("test", "complete.cargo.test"),
    ("check", "complete.cargo.check"),
    ("clippy", "complete.cargo.clippy"),
    ("fmt", "complete.cargo.fmt"),
    ("add", "complete.cargo.add"),
    ("update", "complete.cargo.update"),
    ("doc", "complete.cargo.doc"),
    ("bench", "complete.cargo.bench"),
    ("clean", "complete.cargo.clean"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coral-complete-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn labels(c: &Completion) -> Vec<&str> {
        c.items.iter().map(|i| i.label.as_str()).collect()
    }

    #[test]
    fn over_ssh_only_the_remote_commands_complete() {
        let d = tmp("remote");
        std::fs::write(d.join("local-file.txt"), "").unwrap();
        let cmds = CommandSet::remote(["ll".into(), "lsblk".into()]);
        let ctx = Context {
            cwd: &d,
            commands: &cmds,
            home: None,
        };
        assert_eq!(labels(&complete("ll", 2, &ctx)), ["ll"]);
        assert!(labels(&complete("ls", 2, &ctx)).contains(&"lsblk"));
        // This Mac's files are not on the server.
        assert!(complete("cat lo", 6, &ctx).items.is_empty());
        assert!(complete("./lo", 4, &ctx).items.is_empty());
    }

    #[test]
    fn paths_with_folders_spaces_and_hidden_files() {
        let d = tmp("paths");
        std::fs::create_dir_all(d.join("src/bin")).unwrap();
        std::fs::write(d.join("src/main.rs"), "").unwrap();
        std::fs::write(d.join("Mis notas.txt"), "").unwrap();
        std::fs::write(d.join(".env"), "").unwrap();
        let cmds = CommandSet::default();
        let ctx = Context {
            cwd: &d,
            commands: &cmds,
            home: None,
        };

        let c = complete("cat sr", 6, &ctx);
        assert_eq!(c.range, 4..6);
        assert_eq!(labels(&c), vec!["src/"]);
        assert!(!c.items[0].adds_space());

        let c = complete("cat src/", 8, &ctx);
        assert_eq!(labels(&c), vec!["src/bin/", "src/main.rs"]);

        let c = complete("cat Mis", 7, &ctx);
        assert_eq!(c.items[0].value, "Mis\\ notas.txt");

        let c = complete("cat ", 4, &ctx);
        assert!(!labels(&c).contains(&".env"));
        let c = complete("cat .e", 6, &ctx);
        assert_eq!(labels(&c), vec![".env"]);

        let c = complete("cd ", 3, &ctx);
        assert_eq!(labels(&c), vec!["src/"]);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn git_branches_scripts_and_targets() {
        let d = tmp("proj");
        std::fs::create_dir_all(d.join(".git/refs/heads/feature")).unwrap();
        std::fs::create_dir_all(d.join(".git/refs/remotes/origin")).unwrap();
        std::fs::write(d.join(".git/refs/heads/main"), "x").unwrap();
        std::fs::write(d.join(".git/refs/heads/feature/login"), "x").unwrap();
        std::fs::write(d.join(".git/refs/remotes/origin/release"), "x").unwrap();
        std::fs::write(d.join(".git/packed-refs"), "# pack\nabc refs/tags/v1.0\n").unwrap();
        std::fs::write(
            d.join("package.json"),
            r#"{"scripts":{"dev":"next dev","build":"next build"}}"#,
        )
        .unwrap();
        std::fs::write(
            d.join("Makefile"),
            "# Compila todo\nbuild:\n\tcc x\ntest: build ## Corre tests\n\t./t\nVAR := 1\n",
        )
        .unwrap();
        let cmds = CommandSet::new(["git".into(), "npm".into(), "make".into()]);
        let ctx = Context {
            cwd: &d,
            commands: &cmds,
            home: None,
        };

        let c = complete("git checkout fl", 15, &ctx);
        assert_eq!(c.items[0].label, "feature/login");
        let c = complete("git switch ", 11, &ctx);
        let l = labels(&c);
        assert!(
            l.contains(&"main") && l.contains(&"release") && l.contains(&"v1.0"),
            "{l:?}"
        );

        let c = complete("git ch", 6, &ctx);
        assert_eq!(c.items[0].label, "checkout");

        let c = complete("npm run ", 8, &ctx);
        let l = labels(&c);
        assert!(l.contains(&"dev") && l.contains(&"build"));
        assert!(c.items.iter().any(|i| i.detail == "next dev"));

        let c = complete("make ", 5, &ctx);
        let t: Vec<(&str, &str)> = c
            .items
            .iter()
            .map(|i| (i.label.as_str(), i.detail.as_str()))
            .collect();
        assert!(t.contains(&("build", "Compila todo")));
        assert!(t.contains(&("test", "Corre tests")));
        assert_eq!(t.len(), 2);

        let c = complete("gi", 2, &ctx);
        assert_eq!(c.items[0].label, "git");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn ssh_hosts_and_compose_services() {
        let home = tmp("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::write(
            home.join(".ssh/config"),
            "Host *\n  User x\nHost prod web-1\n  HostName 10.0.0.1\nInclude extra\n",
        )
        .unwrap();
        std::fs::write(home.join(".ssh/extra"), "Host db\n").unwrap();
        std::fs::write(
            home.join("compose.yaml"),
            "services:\n  api:\n    image: x\n  db:\n    image: y\nvolumes:\n  data:\n",
        )
        .unwrap();
        let cmds = CommandSet::default();
        let ctx = Context {
            cwd: &home,
            commands: &cmds,
            home: Some(home.clone()),
        };
        let c = complete("ssh ", 4, &ctx);
        let mut l = labels(&c);
        l.sort();
        assert_eq!(l, vec!["db", "prod", "web-1"]);
        assert!(c.items.iter().any(|i| i.detail == "10.0.0.1"));
        let c = complete("docker compose logs ", 20, &ctx);
        let mut l = labels(&c);
        l.sort();
        assert_eq!(l, vec!["api", "db"]);
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn common_prefix_and_word_in_the_middle() {
        let d = tmp("mid");
        std::fs::write(d.join("readme-one.md"), "").unwrap();
        std::fs::write(d.join("readme-two.md"), "").unwrap();
        let cmds = CommandSet::default();
        let ctx = Context {
            cwd: &d,
            commands: &cmds,
            home: None,
        };
        let c = complete("cat rea && ls", 7, &ctx);
        assert_eq!(c.range, 4..7);
        assert_eq!(c.common_prefix().as_deref(), Some("readme-"));
        std::fs::remove_dir_all(&d).ok();
    }
}
