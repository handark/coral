//! What kind of project a folder holds and how to start it.
//!
//! Only reads small manifest files (`package.json`, `Cargo.toml`, lockfiles,
//! `.env.example` key names...). Never runs anything and never reads the
//! values in `.env` files. The AI is only asked when this finds nothing.

use coral_i18n::t;
use std::path::{Path, PathBuf};

/// A command to run, with a short note on why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub command: String,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub root: PathBuf,
    /// «Proyecto Next.js 16 con Prisma y pnpm».
    pub title: String,
    /// Files the guess comes from, relative to `root`.
    pub sources: Vec<String>,
    /// Setup, in order: install, env, database, run.
    pub steps: Vec<Step>,
    /// Other useful commands (tests, build, lint).
    pub extras: Vec<Step>,
}

impl Project {
    /// Every command it offers, setup first.
    pub fn commands(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().chain(self.extras.iter())
    }
}

/// The project at `dir`, if it is the root of one we know.
pub fn detect(dir: &Path) -> Option<Project> {
    let mut d = Detector::new(dir);
    d.node();
    d.rust();
    d.python();
    d.go();
    d.ruby();
    d.zig();
    d.make();
    d.compose();
    d.finish()
}

/// A folder with a README but nothing we recognise: worth asking the AI.
pub fn unknown_with_readme(dir: &Path) -> Option<PathBuf> {
    [
        "README.md",
        "README",
        "readme.md",
        "README.rst",
        "README.txt",
    ]
    .iter()
    .map(|n| dir.join(n))
    .find(|p| p.is_file())
}

struct Detector<'a> {
    dir: &'a Path,
    kinds: Vec<String>,
    with: Vec<String>,
    manager: Option<String>,
    sources: Vec<String>,
    steps: Vec<Step>,
    extras: Vec<Step>,
}

fn step(command: impl Into<String>, note: impl Into<String>) -> Step {
    Step {
        command: command.into(),
        note: note.into(),
    }
}

impl<'a> Detector<'a> {
    fn new(dir: &'a Path) -> Self {
        Self {
            dir,
            kinds: Vec::new(),
            with: Vec::new(),
            manager: None,
            sources: Vec::new(),
            steps: Vec::new(),
            extras: Vec::new(),
        }
    }

    fn has(&self, rel: &str) -> bool {
        self.dir.join(rel).exists()
    }

    fn read(&self, rel: &str) -> Option<String> {
        let p = self.dir.join(rel);
        // Manifests are small; a huge file is not one.
        if std::fs::metadata(&p).ok()?.len() > 512 * 1024 {
            return None;
        }
        std::fs::read_to_string(p).ok()
    }

    fn source(&mut self, rel: &str) {
        if !self.sources.iter().any(|s| s == rel) {
            self.sources.push(rel.to_owned());
        }
    }

    fn first_existing<'b>(&self, names: &[&'b str]) -> Option<&'b str> {
        names.iter().copied().find(|n| self.has(n))
    }

    fn push_step(&mut self, s: Step) {
        if !self.steps.iter().any(|x| x.command == s.command) {
            self.steps.push(s);
        }
    }

    fn push_extra(&mut self, s: Step) {
        if !self.extras.iter().any(|x| x.command == s.command)
            && !self.steps.iter().any(|x| x.command == s.command)
        {
            self.extras.push(s);
        }
    }

    // ---- Node -----------------------------------------------------------

    fn node(&mut self) {
        let Some(text) = self.read("package.json") else {
            return;
        };
        let Ok(pkg) = serde_json::from_str::<serde_json::Value>(&text) else {
            return;
        };
        self.source("package.json");
        let deps = |name: &str| -> Option<String> {
            ["dependencies", "devDependencies"]
                .iter()
                .find_map(|k| pkg.get(k)?.get(name)?.as_str().map(str::to_owned))
        };
        let scripts: Vec<(String, String)> = pkg
            .get("scripts")
            .and_then(|s| s.as_object())
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_owned()))
                    .collect()
            })
            .unwrap_or_default();
        let script = |name: &str| scripts.iter().find(|(k, _)| k == name).map(|(_, v)| v);

        let declared = pkg
            .get("packageManager")
            .and_then(|v| v.as_str())
            .and_then(|s| s.split('@').next())
            .map(str::to_owned);
        let lock = self.first_existing(&[
            "pnpm-lock.yaml",
            "yarn.lock",
            "bun.lock",
            "bun.lockb",
            "package-lock.json",
        ]);
        if let Some(l) = lock {
            self.source(l);
        }
        let pm = declared
            .filter(|m| ["npm", "pnpm", "yarn", "bun"].contains(&m.as_str()))
            .or_else(|| {
                lock.map(|l| match l {
                    "pnpm-lock.yaml" => "pnpm",
                    "yarn.lock" => "yarn",
                    "bun.lock" | "bun.lockb" => "bun",
                    _ => "npm",
                })
                .map(str::to_owned)
            })
            .unwrap_or_else(|| "npm".into());
        let run = |s: &str| match pm.as_str() {
            "npm" if s == "start" || s == "test" => format!("npm {s}"),
            "npm" => format!("npm run {s}"),
            "bun" => format!("bun run {s}"),
            other => format!("{other} {s}"),
        };
        let exec = |tool: &str| match pm.as_str() {
            "npm" => format!("npx {tool}"),
            "bun" => format!("bunx {tool}"),
            other => format!("{other} {tool}"),
        };

        // What it is.
        let major = |spec: &str| {
            spec.trim_start_matches(['^', '~', '>', '=', ' ', 'v'])
                .split('.')
                .next()
                .filter(|m| !m.is_empty() && m.chars().all(|c| c.is_ascii_digit()))
                .map(|m| format!(" {m}"))
                .unwrap_or_default()
        };
        let (kind, port) = if let Some(v) = deps("next") {
            if let Some(c) =
                self.first_existing(&["next.config.ts", "next.config.js", "next.config.mjs"])
            {
                self.source(c);
            }
            (format!("Next.js{}", major(&v)), Some(3000))
        } else if let Some(v) = deps("@angular/core") {
            if self.has("angular.json") {
                self.source("angular.json");
            }
            (format!("Angular{}", major(&v)), Some(4200))
        } else if deps("@nestjs/core").is_some() {
            ("NestJS".into(), Some(3000))
        } else if deps("astro").is_some() {
            ("Astro".into(), Some(4321))
        } else if deps("@sveltejs/kit").is_some() {
            ("SvelteKit".into(), Some(5173))
        } else if deps("nuxt").is_some() {
            ("Nuxt".into(), Some(3000))
        } else if deps("@remix-run/react").is_some() || deps("react-router").is_some() {
            ("React Router".into(), Some(5173))
        } else if deps("expo").is_some() {
            ("Expo".into(), None)
        } else if deps("electron").is_some() {
            ("Electron".into(), None)
        } else if deps("@tauri-apps/api").is_some() {
            ("Tauri".into(), None)
        } else if deps("vite").is_some() {
            let what = if deps("react").is_some() {
                "Vite + React"
            } else if deps("vue").is_some() {
                "Vite + Vue"
            } else {
                "Vite"
            };
            (what.into(), Some(5173))
        } else if deps("express").is_some() || deps("fastify").is_some() || deps("hono").is_some() {
            ("Node (API)".into(), None)
        } else {
            ("Node".into(), None)
        };
        self.kinds.push(kind);
        self.manager = Some(pm.clone());

        // Install.
        if !self.has("node_modules") {
            let install = if pm == "yarn" {
                "yarn".to_owned()
            } else {
                format!("{pm} install")
            };
            self.push_step(step(install, t!("project.dependencies")));
        }

        // Environment.
        self.env_file(if self.kinds[0].starts_with("Next") {
            ".env.local"
        } else {
            ".env"
        });

        // Database.
        let prisma = self.has("prisma/schema.prisma") || deps("prisma").is_some();
        if prisma {
            self.with.push("Prisma".into());
            if self.has("prisma/schema.prisma") {
                self.source("prisma/schema.prisma");
            }
            if self.has("prisma/migrations") {
                self.push_step(step(exec("prisma migrate dev"), t!("project.tables")));
            } else {
                self.push_step(step(exec("prisma generate"), t!("project.db_client")));
            }
        }
        if deps("drizzle-kit").is_some() {
            self.with.push("Drizzle".into());
            if script("db:migrate").is_some() {
                self.push_step(step(run("db:migrate"), t!("project.migrations")));
            }
        }

        // Run.
        let port_note = |p: Option<u16>| p.map(|p| t!("project.opens", port = p));
        let dev = ["dev", "start:dev", "develop", "serve", "start"]
            .iter()
            .find(|s| script(s).is_some());
        if dev.is_none() && script("tauri").is_some() {
            self.push_step(step(
                format!("{} dev", run("tauri")),
                t!("project.opens_app"),
            ));
        }
        if let Some(s) = dev {
            let body = script(s).cloned().unwrap_or_default();
            let note = guess_port(&body)
                .map(|p| t!("project.opens", port = p))
                .or_else(|| port_note(port))
                .unwrap_or_else(|| t!("project.dev").into());
            self.push_step(step(run(s), note));
        }
        for (name, note) in [
            ("test", t!("project.test")),
            ("build", t!("project.build")),
            ("lint", t!("project.lint")),
            ("typecheck", t!("project.types")),
            ("start", t!("project.production")),
        ] {
            if script(name).is_some() {
                self.push_extra(step(run(name), note));
            }
        }
        if let Some(v) = self.read(".nvmrc").or_else(|| self.read(".node-version")) {
            let v = v.trim().trim_start_matches('v').to_owned();
            if !v.is_empty() && v.len() < 16 {
                self.source(if self.has(".nvmrc") {
                    ".nvmrc"
                } else {
                    ".node-version"
                });
                self.steps.insert(0, step("nvm use", format!("Node {v}")));
            }
        }
    }

    /// `cp .env.example .env` when the example exists and the real one not.
    fn env_file(&mut self, target: &str) {
        let Some(example) = self.first_existing(&[".env.example", ".env.sample", ".env.template"])
        else {
            return;
        };
        if self.has(".env") || self.has(target) {
            return;
        }
        self.source(example);
        let keys: Vec<String> = self
            .read(example)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let l = l.trim();
                if l.starts_with('#') {
                    return None;
                }
                let l = l.strip_prefix("export ").unwrap_or(l);
                let (k, _) = l.split_once('=')?;
                let k = k.trim();
                (!k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
                    .then(|| k.to_owned())
            })
            .collect();
        // Name one key only when it is the one everybody knows.
        let known = ["DATABASE_URL", "MONGODB_URI", "REDIS_URL", "API_KEY"]
            .iter()
            .find(|k| keys.iter().any(|x| x == *k));
        let note = match (keys.len(), known) {
            (0, _) => t!("project.env").to_owned(),
            (1, _) => t!("project.fill", key = keys[0]),
            (n, Some(k)) => t!("project.fill_more", key = k, n = n - 1),
            (n, None) => t!("project.fill_count", n = n),
        };
        self.push_step(step(format!("cp {example} {target}"), note));
    }

    // ---- Rust -----------------------------------------------------------

    fn rust(&mut self) {
        let Some(text) = self.read("Cargo.toml") else {
            return;
        };
        let Ok(doc) = text.parse::<toml::Table>() else {
            return;
        };
        self.source("Cargo.toml");
        let members = doc
            .get("workspace")
            .and_then(|w| w.get("members"))
            .and_then(|m| m.as_array())
            .map(|m| m.len());
        self.kinds.push(match members {
            Some(_) => "Rust (workspace)".into(),
            None => "Rust".into(),
        });
        self.manager.get_or_insert_with(|| "cargo".into());
        // Some repos wrap cargo (env vars, toolchains): use their script.
        let cargo = if self.has("script/cargo") {
            self.source("script/cargo");
            "script/cargo"
        } else {
            "cargo"
        };
        self.push_step(step(format!("{cargo} build"), t!("project.build")));
        let has_bin = self.has("src/main.rs") || doc.get("bin").is_some();
        if has_bin {
            self.push_step(step(format!("{cargo} run"), t!("project.run")));
        } else if let Some(name) = self.workspace_bin(&doc) {
            self.push_step(step(format!("{cargo} run -p {name}"), t!("project.run")));
        }
        self.push_extra(step(format!("{cargo} test"), t!("project.test")));
        self.push_extra(step(format!("{cargo} clippy"), t!("project.lint")));
    }

    /// The one workspace member that builds a program, if there is one.
    fn workspace_bin(&self, doc: &toml::Table) -> Option<String> {
        let members = doc.get("workspace")?.get("members")?.as_array()?;
        let mut dirs = Vec::new();
        for m in members.iter().filter_map(|m| m.as_str()) {
            match m.strip_suffix("/*") {
                Some(parent) => {
                    let mut found: Vec<PathBuf> = std::fs::read_dir(self.dir.join(parent))
                        .ok()?
                        .filter_map(Result::ok)
                        .map(|e| e.path())
                        .collect();
                    found.sort();
                    dirs.extend(found);
                }
                None => dirs.push(self.dir.join(m)),
            }
        }
        let bins: Vec<String> = dirs
            .iter()
            .filter_map(|d| {
                let man = std::fs::read_to_string(d.join("Cargo.toml")).ok()?;
                let t = man.parse::<toml::Table>().ok()?;
                (d.join("src/main.rs").is_file() || t.get("bin").is_some())
                    .then(|| t.get("package")?.get("name")?.as_str().map(str::to_owned))?
            })
            .collect();
        match bins.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    // ---- Python ---------------------------------------------------------

    fn python(&mut self) {
        let pyproject = self.read("pyproject.toml");
        let reqs = self.has("requirements.txt");
        if pyproject.is_none() && !reqs {
            return;
        }
        let tool = if self.has("uv.lock") {
            self.source("uv.lock");
            "uv"
        } else if self.has("poetry.lock") {
            self.source("poetry.lock");
            "poetry"
        } else {
            "pip"
        };
        if pyproject.is_some() {
            self.source("pyproject.toml");
        }
        if reqs {
            self.source("requirements.txt");
        }
        let text =
            pyproject.unwrap_or_default() + &self.read("requirements.txt").unwrap_or_default();
        let lower = text.to_lowercase();
        let django = self.has("manage.py");
        let kind = if django {
            "Django"
        } else if lower.contains("fastapi") {
            "FastAPI"
        } else if lower.contains("flask") {
            "Flask"
        } else {
            "Python"
        };
        self.kinds.push(kind.into());
        self.manager.get_or_insert_with(|| tool.into());
        let runner = match tool {
            "uv" => "uv run ",
            "poetry" => "poetry run ",
            _ => "",
        };
        match tool {
            "uv" => self.push_step(step("uv sync", t!("project.env_deps"))),
            "poetry" => self.push_step(step("poetry install", t!("project.env_deps"))),
            _ => {
                if !self.has(".venv") && !self.has("venv") {
                    self.push_step(step(
                        "python3 -m venv .venv && source .venv/bin/activate",
                        t!("project.venv"),
                    ));
                }
                let install = if reqs {
                    "pip install -r requirements.txt"
                } else {
                    "pip install -e ."
                };
                self.push_step(step(install, t!("project.dependencies")));
            }
        }
        self.env_file(".env");
        if django {
            self.push_step(step(
                format!("{runner}python manage.py migrate"),
                t!("project.tables"),
            ));
            self.push_step(step(
                format!("{runner}python manage.py runserver"),
                t!("project.opens", port = 8000),
            ));
        } else if kind == "FastAPI" {
            if let Some(app) = ["main.py", "app/main.py", "src/main.py"]
                .iter()
                .find(|p| self.has(p))
            {
                let module = app.trim_end_matches(".py").replace('/', ".");
                self.push_step(step(
                    format!("{runner}uvicorn {module}:app --reload"),
                    t!("project.opens", port = 8000),
                ));
            }
        } else if kind == "Flask" {
            self.push_step(step(
                format!("{runner}flask run"),
                t!("project.opens", port = 5000),
            ));
        } else if let Some(main) = ["main.py", "app.py"].iter().find(|p| self.has(p)) {
            self.push_step(step(format!("{runner}python {main}"), t!("project.run")));
        }
        if self.has("tests") || lower.contains("pytest") {
            self.push_extra(step(format!("{runner}pytest"), t!("project.test")));
        }
    }

    // ---- Go, Ruby ---------------------------------------------------------

    fn go(&mut self) {
        if !self.has("go.mod") {
            return;
        }
        self.source("go.mod");
        self.kinds.push("Go".into());
        self.manager.get_or_insert_with(|| "go".into());
        self.push_step(step("go mod download", t!("project.dependencies")));
        if self.has("main.go") {
            self.push_step(step("go run .", t!("project.run")));
        } else if let Ok(rd) = std::fs::read_dir(self.dir.join("cmd")) {
            let mut cmds: Vec<String> = rd
                .filter_map(Result::ok)
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect();
            cmds.sort();
            if let Some(c) = cmds.first() {
                self.push_step(step(format!("go run ./cmd/{c}"), t!("project.run")));
            }
        }
        self.push_extra(step("go test ./...", t!("project.test")));
        self.push_extra(step("go build ./...", t!("project.build")));
    }

    fn ruby(&mut self) {
        if !self.has("Gemfile") {
            return;
        }
        self.source("Gemfile");
        let rails = self.has("bin/rails");
        self.kinds.push(if rails { "Rails" } else { "Ruby" }.into());
        self.manager.get_or_insert_with(|| "bundler".into());
        self.push_step(step("bundle install", t!("project.dependencies")));
        if rails {
            self.push_step(step("bin/rails db:prepare", t!("project.database")));
            self.push_step(step("bin/rails server", t!("project.opens", port = 3000)));
            self.push_extra(step("bin/rails test", t!("project.test")));
        }
    }

    fn zig(&mut self) {
        if !self.has("build.zig") {
            return;
        }
        self.source("build.zig");
        self.kinds.push("Zig".into());
        self.push_step(step("zig build", t!("project.build")));
        let text = self.read("build.zig").unwrap_or_default();
        if text.contains("\"run\"") {
            self.push_step(step("zig build run", t!("project.run")));
        }
        if text.contains("\"test\"") {
            self.push_extra(step("zig build test", t!("project.test")));
        }
    }

    // ---- Make, Docker ---------------------------------------------------

    fn make(&mut self) {
        let Some(name) = self.first_existing(&["Makefile", "makefile", "GNUmakefile"]) else {
            return;
        };
        let text = self.read(name).unwrap_or_default();
        let targets: Vec<String> = text
            .lines()
            .filter(|l| !l.starts_with(['\t', ' ', '#', '.']))
            .filter_map(|l| {
                let (t, rest) = l.split_once(':')?;
                // Skip variable assignments like `X := y`.
                if rest.starts_with('=') {
                    return None;
                }
                let t = t.trim();
                (!t.is_empty()
                    && t.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .then(|| t.to_owned())
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        self.source(name);
        let alone = self.kinds.is_empty();
        if alone {
            self.kinds.push("Make".into());
        }
        let known = [
            ("setup", t!("project.setup")),
            ("install", t!("project.dependencies")),
            ("deps", t!("project.dependencies")),
            ("dev", t!("project.dev")),
            ("run", t!("project.run")),
            ("start", t!("project.start")),
            ("serve", t!("project.start")),
        ];
        for (t, note) in known {
            if targets.iter().any(|x| x == t) {
                let s = step(format!("make {t}"), note);
                if alone {
                    self.push_step(s);
                } else {
                    self.push_extra(s);
                }
            }
        }
        for (t, note) in [
            ("test", t!("project.test")),
            ("build", t!("project.build")),
            ("lint", t!("project.lint_short")),
        ] {
            if targets.iter().any(|x| x == t) {
                self.push_extra(step(format!("make {t}"), note));
            }
        }
        if alone && self.steps.is_empty() {
            self.push_step(step("make", t!("project.target", name = targets[0])));
        }
    }

    fn compose(&mut self) {
        let Some(name) = self.first_existing(&[
            "compose.yaml",
            "compose.yml",
            "docker-compose.yml",
            "docker-compose.yaml",
        ]) else {
            return;
        };
        self.source(name);
        let services = compose_services(&self.read(name).unwrap_or_default());
        let note = if services.is_empty() {
            t!("project.services").to_owned()
        } else {
            services
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        };
        if self.kinds.is_empty() {
            self.kinds.push("Docker Compose".into());
        } else {
            self.with.push("Docker".into());
        }
        // Databases have to be up before migrations run.
        let up = step("docker compose up -d", note);
        let at = self
            .steps
            .iter()
            .position(|s| {
                [
                    t!("project.tables"),
                    t!("project.migrations"),
                    t!("project.database"),
                    t!("project.db_client"),
                ]
                .contains(&s.note.as_str())
            })
            .unwrap_or(self.steps.len());
        if !self.steps.iter().any(|s| s.command == up.command) {
            self.steps.insert(at, up);
        }
    }

    fn finish(self) -> Option<Project> {
        if self.kinds.is_empty() || self.steps.is_empty() && self.extras.is_empty() {
            return None;
        }
        let mut extra = self.with.clone();
        if let Some(m) = &self.manager
            && ["npm", "pnpm", "yarn", "bun", "uv", "poetry"].contains(&m.as_str())
        {
            extra.push(m.clone());
        }
        let kind = coral_i18n::join(&self.kinds);
        let title = if extra.is_empty() {
            t!("project.title", kind = kind)
        } else {
            t!(
                "project.title_with",
                kind = kind,
                tools = coral_i18n::join(&extra)
            )
        };
        Some(Project {
            root: self.dir.to_path_buf(),
            title,
            sources: self.sources,
            steps: self.steps,
            extras: self.extras,
        })
    }
}

/// `next dev -p 4000`, `vite --port 8080` → the port.
fn guess_port(script: &str) -> Option<u16> {
    let words: Vec<&str> = script.split_whitespace().collect();
    for (i, w) in words.iter().enumerate() {
        if let Some(v) = w.strip_prefix("--port=") {
            return v.parse().ok();
        }
        if (*w == "-p" || *w == "--port")
            && let Some(v) = words.get(i + 1)
        {
            return v.parse().ok();
        }
    }
    None
}

/// Top-level service names of a compose file, without a YAML parser.
fn compose_services(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    let mut indent = None;
    for line in text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let lead = line.len() - line.trim_start().len();
        if lead == 0 {
            inside = line.trim_end() == "services:";
            indent = None;
            continue;
        }
        if !inside {
            continue;
        }
        let want = *indent.get_or_insert(lead);
        if lead == want
            && let Some(name) = line.trim().strip_suffix(':')
        {
            out.push(name.trim_matches(['"', '\'']).to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn dir(name: &str, files: &[(&str, &str)]) -> Dir {
        let d = std::env::temp_dir().join(format!("coral-proj-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (path, body) in files {
            let p = d.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn commands(p: &Project) -> Vec<&str> {
        p.steps.iter().map(|s| s.command.as_str()).collect()
    }

    #[test]
    fn next_with_prisma_and_pnpm() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        let d = dir(
            "next",
            &[
                (
                    "package.json",
                    r#"{"scripts":{"dev":"next dev","build":"next build","lint":"eslint ."},
                       "dependencies":{"next":"^16.0.1","react":"19"},
                       "devDependencies":{"prisma":"6"}}"#,
                ),
                ("pnpm-lock.yaml", ""),
                ("prisma/schema.prisma", ""),
                ("prisma/migrations/x/migration.sql", ""),
                (
                    ".env.example",
                    "# db\nDATABASE_URL=postgres://x\nAUTH_SECRET=\n",
                ),
            ],
        );
        let p = detect(&d.0).unwrap();
        assert_eq!(p.title, "Proyecto Next.js 16 con Prisma y pnpm");
        assert_eq!(
            commands(&p),
            [
                "pnpm install",
                "cp .env.example .env.local",
                "pnpm prisma migrate dev",
                "pnpm dev"
            ]
        );
        assert_eq!(p.steps[1].note, "rellena DATABASE_URL y 1 más");
        assert_eq!(p.steps[3].note, "abre :3000");
        assert!(p.sources.contains(&"pnpm-lock.yaml".to_owned()));
        assert_eq!(p.extras.len(), 2);
        // Another language changes the words, never the commands.
        coral_i18n::set_for_thread(coral_i18n::Lang::En);
        let en = detect(&d.0).unwrap();
        assert_eq!(en.title, "Next.js 16 project with Prisma and pnpm");
        assert_eq!(en.steps[1].note, "fill in DATABASE_URL and 1 more");
        assert_eq!(commands(&en), commands(&p));
    }

    #[test]
    fn angular_with_npm_installed_already() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        let d = dir(
            "ng",
            &[
                (
                    "package.json",
                    r#"{"scripts":{"start":"ng serve","test":"ng test"},
                       "dependencies":{"@angular/core":"~19.2.0"}}"#,
                ),
                ("package-lock.json", "{}"),
                ("angular.json", "{}"),
                ("node_modules/.keep", ""),
            ],
        );
        let p = detect(&d.0).unwrap();
        assert_eq!(p.title, "Proyecto Angular 19 con npm");
        assert_eq!(commands(&p), ["npm start"]);
        assert_eq!(p.steps[0].note, "abre :4200");
        assert_eq!(p.extras[0].command, "npm test");
    }

    #[test]
    fn vite_port_from_the_script_and_nvmrc() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        let d = dir(
            "vite",
            &[
                (
                    "package.json",
                    r#"{"scripts":{"dev":"vite --port 8080"},"devDependencies":{"vite":"6","react":"19"}}"#,
                ),
                ("yarn.lock", ""),
                (".nvmrc", "v22\n"),
            ],
        );
        let p = detect(&d.0).unwrap();
        assert_eq!(p.title, "Proyecto Vite + React con yarn");
        assert_eq!(commands(&p), ["nvm use", "yarn", "yarn dev"]);
        assert_eq!(p.steps[0].note, "Node 22");
        assert_eq!(p.steps[2].note, "abre :8080");
    }

    #[test]
    fn rust_workspace_with_compose_db() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        let d = dir(
            "rs",
            &[
                ("Cargo.toml", "[workspace]\nmembers = [\"a\", \"b\"]\n"),
                (
                    "docker-compose.yml",
                    "version: '3'\nservices:\n  db:\n    image: postgres\n  redis:\n    image: redis\n",
                ),
            ],
        );
        let p = detect(&d.0).unwrap();
        assert_eq!(p.title, "Proyecto Rust (workspace) con Docker");
        assert_eq!(commands(&p), ["cargo build", "docker compose up -d"]);
        assert_eq!(p.steps[1].note, "db, redis");
    }

    #[test]
    fn python_flavours() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        let d = dir(
            "dj",
            &[
                ("pyproject.toml", "[project]\ndependencies=[\"django\"]\n"),
                ("uv.lock", ""),
                ("manage.py", ""),
            ],
        );
        let p = detect(&d.0).unwrap();
        assert_eq!(p.title, "Proyecto Django con uv");
        assert_eq!(
            commands(&p),
            [
                "uv sync",
                "uv run python manage.py migrate",
                "uv run python manage.py runserver"
            ]
        );
        let d = dir(
            "fa",
            &[("requirements.txt", "fastapi\nuvicorn\n"), ("main.py", "")],
        );
        let p = detect(&d.0).unwrap();
        assert_eq!(
            commands(&p),
            [
                "python3 -m venv .venv && source .venv/bin/activate",
                "pip install -r requirements.txt",
                "uvicorn main:app --reload"
            ]
        );
    }

    #[test]
    fn go_ruby_and_make() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        let d = dir("go", &[("go.mod", "module x"), ("cmd/api/main.go", "")]);
        assert_eq!(
            commands(&detect(&d.0).unwrap()),
            ["go mod download", "go run ./cmd/api"]
        );
        let d = dir("rb", &[("Gemfile", ""), ("bin/rails", "")]);
        assert_eq!(detect(&d.0).unwrap().title, "Proyecto Rails");
        let d = dir(
            "mk",
            &[(
                "Makefile",
                "CC := gcc\n.PHONY: all\nall: build\nsetup:\n\t./x\nbuild:\n\tcc\ntest:\n\tt\n",
            )],
        );
        let p = detect(&d.0).unwrap();
        assert_eq!(commands(&p), ["make setup"]);
        assert_eq!(p.extras.len(), 2);
    }

    #[test]
    fn tauri_zig_and_workspace_programs() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        let d = dir(
            "tauri",
            &[
                (
                    "package.json",
                    r#"{"scripts":{"tauri":"tauri"},"devDependencies":{"@tauri-apps/api":"2"}}"#,
                ),
                ("package-lock.json", ""),
            ],
        );
        assert_eq!(
            commands(&detect(&d.0).unwrap()),
            ["npm install", "npm run tauri dev"]
        );
        let d = dir(
            "ws",
            &[
                ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
                ("crates/lib/Cargo.toml", "[package]\nname = \"lib\"\n"),
                ("crates/lib/src/lib.rs", ""),
                ("crates/app/Cargo.toml", "[package]\nname = \"app\"\n"),
                ("crates/app/src/main.rs", ""),
            ],
        );
        assert_eq!(
            commands(&detect(&d.0).unwrap()),
            ["cargo build", "cargo run -p app"]
        );
        let d = dir(
            "zig",
            &[
                (
                    "build.zig",
                    "b.step(\"run\", \"\"); b.step(\"test\", \"\");",
                ),
                ("Makefile", "build:\n\tzig build\n"),
            ],
        );
        let p = detect(&d.0).unwrap();
        assert_eq!(p.title, "Proyecto Zig");
        assert_eq!(commands(&p), ["zig build", "zig build run"]);
    }

    #[test]
    fn plain_folders_are_not_projects() {
        let d = dir("plain", &[("notes.txt", "hola"), ("README.md", "# x")]);
        assert!(detect(&d.0).is_none());
        assert!(unknown_with_readme(&d.0).is_some());
        // A broken manifest is not a crash.
        let d = dir("broken", &[("package.json", "{nope")]);
        assert!(detect(&d.0).is_none());
    }

    /// Eval over real checkouts: `CORAL_PROJECTS_DIR=~/code cargo test -p
    /// coral_project real_repos -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_repos() {
        let root = std::env::var_os("CORAL_PROJECTS_DIR")
            .map(PathBuf::from)
            .unwrap();
        let mut dirs = Vec::new();
        for e in std::fs::read_dir(&root).unwrap().flatten() {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            dirs.push(p.clone());
            for e in std::fs::read_dir(&p).into_iter().flatten().flatten() {
                let q = e.path();
                if q.is_dir() && !q.file_name().unwrap().to_string_lossy().starts_with('.') {
                    dirs.push(q);
                }
            }
        }
        let (mut found, mut runnable) = (0, 0);
        for d in &dirs {
            if let Some(p) = detect(d) {
                found += 1;
                let starts = p.steps.iter().any(|s| {
                    ["abre", "ejecuta", "arranca", "modo desarrollo"]
                        .iter()
                        .any(|w| s.note.contains(w))
                });
                runnable += usize::from(starts);
                println!(
                    "{} {}\n   {}\n   {}",
                    if starts { "▶" } else { "·" },
                    d.strip_prefix(&root).unwrap().display(),
                    p.title,
                    p.steps
                        .iter()
                        .map(|s| s.command.as_str())
                        .collect::<Vec<_>>()
                        .join(" → ")
                );
            }
        }
        println!("{found} proyectos, {runnable} con forma de arrancar");
    }

    #[test]
    fn compose_services_ignores_nested_keys() {
        let s = compose_services(
            "services:\n  web:\n    ports:\n      - 80\n    environment:\n      A: b\n  db:\n    image: x\nvolumes:\n  data:\n",
        );
        assert_eq!(s, ["web", "db"]);
    }
}
