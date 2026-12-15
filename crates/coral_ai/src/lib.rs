//! AI for Coral: Claude, OpenAI, Gemini, any OpenAI-compatible server or
//! Ollama on this Mac (see [`provider`]).
//!
//! Three questions, each one request with a JSON schema for the answer:
//! - a command from plain language (`# busca los .log grandes`);
//! - why a command failed, and the fixed command;
//! - how to start a project the local detector does not know.
//!
//! Nothing is sent without an API key, everything sent goes through
//! [`redact`] first, folders can be excluded, and a monthly limit stops
//! requests once reached. Rust has no official SDK for these APIs, so
//! this speaks plain HTTP.

pub mod provider;
pub mod redact;
pub mod usage;

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

pub use provider::{Provider, Tier};
pub use redact::{Redacted, redact};

/// Keychain service holding the keys; one account per provider.
pub const KEYCHAIN_SERVICE: &str = "Coral";

/// What the user chose in `[ai]` of the config file.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub provider: Provider,
    /// Empty: the provider's usual address.
    pub base_url: String,
    /// Commands and project steps: quick answers. Empty: the provider's.
    pub fast_model: String,
    /// Error explanations: more careful answers. Empty: the provider's.
    pub smart_model: String,
    pub monthly_limit_usd: f64,
    /// Folders (and everything under them) never sent.
    pub excluded_dirs: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider: Provider::Anthropic,
            base_url: String::new(),
            fast_model: String::new(),
            smart_model: String::new(),
            monthly_limit_usd: 5.0,
            excluded_dirs: Vec::new(),
        }
    }
}

impl Settings {
    /// The model for a question: the configured one, unless it is empty or
    /// clearly another provider's (`claude-…` after switching to OpenAI).
    pub fn model(&self, tier: Tier) -> String {
        let set = match tier {
            Tier::Fast => &self.fast_model,
            Tier::Smart => &self.smart_model,
        }
        .trim();
        if set.is_empty() || self.provider.foreign_model(set) {
            self.provider.default_model(tier).to_owned()
        } else {
            set.to_owned()
        }
    }

    pub fn base_url(&self) -> String {
        match self.base_url.trim() {
            "" => self.provider.default_base_url().to_owned(),
            b => b.to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AiError {
    /// No key in the environment or the Keychain.
    NoKey(Provider),
    /// `[ai]` is missing something this provider needs.
    Setup(String),
    OverBudget {
        spent: f64,
        limit: f64,
    },
    /// The folder is in `excluded_dirs`.
    Excluded,
    /// Network or HTTP error, with a message for the user.
    Http(String),
    /// The model declined to answer.
    Refused,
    /// An answer that did not fit the schema.
    BadAnswer(String),
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AiError::NoKey(p) => write!(f, "Falta tu API key de {}", p.label()),
            AiError::Setup(m) => write!(f, "{m}"),
            AiError::OverBudget { spent, limit } => write!(
                f,
                "Llegaste al límite de este mes ({} de {})",
                usd(*spent),
                usd(*limit)
            ),
            AiError::Excluded => write!(f, "Esta carpeta está excluida de la IA"),
            AiError::Http(m) => write!(f, "{m}"),
            AiError::Refused => write!(f, "La IA no quiso responder a esto"),
            AiError::BadAnswer(m) => write!(f, "Respuesta inesperada: {m}"),
        }
    }
}

/// `$0.0123` → «0,012 $»-style short money for the UI.
pub fn usd(v: f64) -> String {
    if v < 0.01 {
        format!("{:.3} $", v).replace('.', ",")
    } else {
        format!("{:.2} $", v).replace('.', ",")
    }
}

/// The provider's key from its environment variable, else from the
/// macOS Keychain.
pub fn api_key(provider: Provider) -> Option<String> {
    for var in provider.env_vars() {
        if let Ok(k) = std::env::var(var)
            && !k.trim().is_empty()
        {
            return Some(k.trim().to_owned());
        }
    }
    let account = provider.keychain_account()?;
    let out = std::process::Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            account,
            "-w",
        ])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let key = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !key.is_empty()).then_some(key)
}

/// The command that saves the key in the Keychain; `security` asks for it
/// without showing it, so it never lands in history.
pub fn keychain_setup_command(provider: Provider) -> String {
    let account = provider.keychain_account().unwrap_or("api-key");
    format!("security add-generic-password -U -s {KEYCHAIN_SERVICE} -a {account} -w")
}

/// Whether `dir` is inside one of the excluded folders.
pub fn is_excluded(settings: &Settings, dir: &Path) -> bool {
    let home = dirs::home_dir();
    settings.excluded_dirs.iter().any(|ex| {
        let ex = match (ex.strip_prefix("~/"), &home) {
            (Some(rest), Some(h)) => h.join(rest),
            _ => ex.into(),
        };
        dir.starts_with(ex)
    })
}

/// Where the question comes from: shared by every request.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub cwd: String,
    /// «Proyecto Next.js 16 con pnpm», when known.
    pub project: Option<String>,
    /// Newest last.
    pub recent_commands: Vec<String>,
}

impl Context {
    fn render(&self) -> String {
        let mut s = format!("Sistema: macOS, zsh\nCarpeta actual: {}\n", self.cwd);
        if let Some(p) = &self.project {
            s.push_str(&format!("Proyecto: {p}\n"));
        }
        if !self.recent_commands.is_empty() {
            s.push_str("Últimos comandos:\n");
            for c in &self.recent_commands {
                s.push_str(&format!("  {c}\n"));
            }
        }
        s
    }
}

/// What a request cost and what it hid.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Receipt {
    pub model: String,
    pub cost_usd: f64,
    pub month_usd: f64,
    /// Secrets replaced before sending.
    pub hidden: usize,
    /// Short list of what was sent, for the UI.
    pub sent: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandAnswer {
    /// Empty when there is no sensible command.
    pub command: String,
    pub explanation: String,
    pub receipt: Receipt,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Explanation {
    pub explanation: String,
    /// Empty when no command fixes it.
    pub fixed_command: String,
    pub receipt: Receipt,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectGuess {
    pub title: String,
    pub steps: Vec<(String, String)>,
    pub receipt: Receipt,
}

const SYSTEM: &str = "Eres el asistente integrado en Coral, una terminal para macOS con zsh. \
Respondes siempre en español, breve y concreto. Los comandos que propones los revisa el \
usuario antes de ejecutarlos: nunca los ejecutas tú. Prefiere herramientas que vienen con \
macOS (BSD) o que el contexto muestra instaladas. No inventes rutas ni nombres que no \
aparezcan en el contexto. En el contexto algunos valores aparecen como [oculto]: son secretos \
que el usuario no comparte, no los pidas.";

/// Turns plain language into one command to review.
pub fn command_for(
    settings: &Settings,
    ctx: &Context,
    ask: &str,
) -> Result<CommandAnswer, AiError> {
    let ask = redact(ask);
    let ctx_text = redact(&ctx.render());
    let user = format!(
        "{}\nPetición: {}\n\nDevuelve un único comando de zsh (puede encadenar con && o |) \
         y una frase que diga qué hace. Si la petición no se puede hacer con un comando, deja \
         `command` vacío y explica por qué.",
        ctx_text.text, ask.text
    );
    let schema = json!({
        "type": "object",
        "properties": {
            "command": {"type": "string"},
            "explanation": {"type": "string"}
        },
        "required": ["command", "explanation"],
        "additionalProperties": false
    });
    let mut sent = vec!["tu petición".to_owned(), "la carpeta".to_owned()];
    if !ctx.recent_commands.is_empty() {
        sent.push(format!("{} comandos recientes", ctx.recent_commands.len()));
    }
    if ctx.project.is_some() {
        sent.push("el tipo de proyecto".into());
    }
    let (v, receipt) = ask_json(
        settings,
        Tier::Fast,
        &user,
        schema,
        ask.hidden + ctx_text.hidden,
        sent,
    )?;
    #[derive(Deserialize)]
    struct A {
        command: String,
        explanation: String,
    }
    let a: A = serde_json::from_value(v).map_err(|e| AiError::BadAnswer(e.to_string()))?;
    Ok(CommandAnswer {
        command: a.command.trim().to_owned(),
        explanation: a.explanation.trim().to_owned(),
        receipt,
    })
}

/// The failed command, its code and the end of its output.
#[derive(Clone, Debug, Default)]
pub struct Failure {
    pub command: String,
    pub exit: i32,
    pub output: String,
}

/// Lines of output sent at most; errors are usually at the end.
pub const OUTPUT_LINES: usize = 80;

/// Why it failed and how to fix it.
pub fn explain(settings: &Settings, ctx: &Context, f: &Failure) -> Result<Explanation, AiError> {
    let lines: Vec<&str> = f.output.lines().collect();
    let tail = lines[lines.len().saturating_sub(OUTPUT_LINES)..].join("\n");
    let ctx_text = redact(&ctx.render());
    let cmd = redact(&f.command);
    let out = redact(&tail);
    let user = format!(
        "{}\nEl comando\n```\n{}\n```\nterminó con código {}. Final de la salida:\n```\n{}\n```\n\n\
         Explica la causa en 2 a 4 frases, sin repetir la salida. Si un comando lo arregla, \
         ponlo en `fixed_command` (uno solo, listo para pegar); si no, déjalo vacío y di en la \
         explicación qué hacer.",
        ctx_text.text, cmd.text, f.exit, out.text
    );
    let schema = json!({
        "type": "object",
        "properties": {
            "explanation": {"type": "string"},
            "fixed_command": {"type": "string"}
        },
        "required": ["explanation", "fixed_command"],
        "additionalProperties": false
    });
    let sent = vec![
        "el comando".to_owned(),
        format!(
            "{} líneas de salida",
            lines
                .len()
                .min(OUTPUT_LINES)
                .max(usize::from(!tail.is_empty()))
        ),
        "la carpeta".to_owned(),
    ];
    let (v, receipt) = ask_json(
        settings,
        Tier::Smart,
        &user,
        schema,
        ctx_text.hidden + cmd.hidden + out.hidden,
        sent,
    )?;
    #[derive(Deserialize)]
    struct A {
        explanation: String,
        fixed_command: String,
    }
    let a: A = serde_json::from_value(v).map_err(|e| AiError::BadAnswer(e.to_string()))?;
    Ok(Explanation {
        explanation: a.explanation.trim().to_owned(),
        fixed_command: a.fixed_command.trim().to_owned(),
        receipt,
    })
}

/// How to start a project from its file list and README.
pub fn project_steps(
    settings: &Settings,
    ctx: &Context,
    files: &[String],
    readme: &str,
) -> Result<ProjectGuess, AiError> {
    let readme: String = readme.chars().take(6000).collect();
    let readme = redact(&readme);
    let ctx_text = redact(&ctx.render());
    let user = format!(
        "{}\nArchivos en la raíz: {}\n\nREADME (inicio):\n```\n{}\n```\n\n\
         Di qué es el proyecto en un título corto («Proyecto …») y los pasos para arrancarlo en \
         local, como máximo 5, cada uno con un comando y una nota de 2 a 4 palabras. Solo \
         comandos que el README o los archivos justifiquen.",
        ctx_text.text,
        files.join(", "),
        readme.text
    );
    let schema = json!({
        "type": "object",
        "properties": {
            "title": {"type": "string"},
            "steps": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "command": {"type": "string"},
                        "note": {"type": "string"}
                    },
                    "required": ["command", "note"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["title", "steps"],
        "additionalProperties": false
    });
    let sent = vec![
        "nombres de archivos de la raíz".to_owned(),
        "el inicio del README".to_owned(),
    ];
    let (v, receipt) = ask_json(
        settings,
        Tier::Fast,
        &user,
        schema,
        readme.hidden + ctx_text.hidden,
        sent,
    )?;
    #[derive(Deserialize)]
    struct S {
        command: String,
        note: String,
    }
    #[derive(Deserialize)]
    struct A {
        title: String,
        steps: Vec<S>,
    }
    let a: A = serde_json::from_value(v).map_err(|e| AiError::BadAnswer(e.to_string()))?;
    Ok(ProjectGuess {
        title: a.title,
        steps: a
            .steps
            .into_iter()
            .take(5)
            .filter(|s| !s.command.trim().is_empty())
            .map(|s| (s.command.trim().to_owned(), s.note.trim().to_owned()))
            .collect(),
        receipt,
    })
}

/// Ollama with no model configured: the first one installed.
fn ollama_model(base: &str, agent: &ureq::Agent) -> Result<String, AiError> {
    let url = format!("{}/api/tags", base.trim_end_matches('/'));
    let v: Value = agent
        .get(&url)
        .call()
        .map_err(|_| ollama_down())?
        .body_mut()
        .read_json()
        .map_err(|_| ollama_down())?;
    v["models"][0]["name"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| {
            AiError::Setup(
                "Ollama no tiene ningún modelo. Descarga uno, por ejemplo `ollama pull qwen3`."
                    .into(),
            )
        })
}

fn ollama_down() -> AiError {
    AiError::Http("Ollama no está abierto. Ábrelo o ejecuta `ollama serve`.".into())
}

fn ask_json(
    settings: &Settings,
    tier: Tier,
    user: &str,
    schema: Value,
    hidden: usize,
    sent: Vec<String>,
) -> Result<(Value, Receipt), AiError> {
    let p = settings.provider;
    let spent = usage::this_month();
    if spent >= settings.monthly_limit_usd {
        return Err(AiError::OverBudget {
            spent,
            limit: settings.monthly_limit_usd,
        });
    }
    let key = api_key(p);
    if key.is_none() && p.needs_key() {
        return Err(AiError::NoKey(p));
    }
    let base = settings.base_url();
    if base.is_empty() {
        return Err(AiError::Setup(
            "Falta `base_url` en [ai]: la dirección de tu proveedor, por ejemplo \
             https://openrouter.ai/api/v1"
                .into(),
        ));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(90)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut model = settings.model(tier);
    if model.is_empty() {
        model = match p {
            Provider::Ollama => ollama_model(&base, &agent)?,
            _ => {
                return Err(AiError::Setup(
                    "Falta el modelo: pon `fast_model` y `smart_model` en [ai].".into(),
                ));
            }
        };
    }
    let mut last = String::new();
    for attempt in 0..provider::attempts(p) {
        let req = provider::build(&provider::Ask {
            provider: p,
            base_url: &base,
            key: key.as_deref(),
            model: &model,
            system: SYSTEM,
            user,
            schema: &schema,
            attempt,
        });
        let mut http = agent
            .post(&req.url)
            .header("content-type", "application/json");
        for (h, v) in &req.headers {
            http = http.header(*h, v);
        }
        let mut resp = match http.send_json(&req.body) {
            Ok(r) => r,
            Err(_) if p == Provider::Ollama => return Err(ollama_down()),
            Err(e) => {
                return Err(AiError::Http(format!(
                    "Sin conexión con {}: {e}",
                    p.label()
                )));
            }
        };
        let status = resp.status().as_u16();
        let v: Value = resp
            .body_mut()
            .read_json()
            .map_err(|e| AiError::Http(format!("Respuesta ilegible ({status}): {e}")))?;
        // A 400 is often a server that does not take the strict schema:
        // try the next, looser shape.
        if status == 400 && attempt + 1 < provider::attempts(p) {
            last = provider::http_message(p, status, &v, &model);
            continue;
        }
        if status != 200 {
            return Err(AiError::Http(provider::http_message(p, status, &v, &model)));
        }
        let reply = provider::parse(p, &model, &v);
        let cost = usage::cost(p, &reply.model, reply.input_tokens, reply.output_tokens);
        let month = usage::add(cost);
        if reply.refused {
            return Err(AiError::Refused);
        }
        if reply.truncated {
            return Err(AiError::BadAnswer("respuesta cortada".into()));
        }
        let parsed = provider::extract_json(&reply.text)
            .ok_or_else(|| AiError::BadAnswer(one_line(&reply.text)))?;
        return Ok((
            parsed,
            Receipt {
                model: reply.model,
                cost_usd: cost,
                month_usd: month,
                hidden,
                sent,
            },
        ));
    }
    Err(AiError::Http(last))
}

fn one_line(s: &str) -> String {
    let first: String = s.lines().next().unwrap_or("").chars().take(80).collect();
    if first.is_empty() {
        "vacía".into()
    } else {
        first
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_fall_back_to_the_providers_own() {
        let mut s = Settings::default();
        assert_eq!(s.model(Tier::Fast), "claude-haiku-5-5");
        s.provider = Provider::OpenAi;
        s.fast_model = "claude-haiku-5-5".into();
        assert_eq!(s.model(Tier::Fast), "gpt-6-luna");
        s.smart_model = "gpt-6.3-astra".into();
        assert_eq!(s.model(Tier::Smart), "gpt-6.3-astra");
        assert_eq!(s.base_url(), "https://api.openai.com/v1");
        s.provider = Provider::Compatible;
        assert_eq!(s.base_url(), "");
    }

    #[test]
    fn each_provider_has_its_own_keychain_account() {
        assert!(keychain_setup_command(Provider::Anthropic).contains("-a anthropic-api-key"));
        assert!(keychain_setup_command(Provider::Gemini).contains("-a gemini-api-key"));
        assert!(!keychain_setup_command(Provider::OpenAi).contains("anthropic"));
    }

    #[test]
    fn excluded_folders_cover_their_children() {
        let s = Settings {
            excluded_dirs: vec!["/work/secret".into()],
            ..Settings::default()
        };
        assert!(is_excluded(&s, Path::new("/work/secret/app")));
        assert!(!is_excluded(&s, Path::new("/work/secrets")));
        assert!(!is_excluded(&s, Path::new("/work")));
    }

    #[test]
    fn context_is_redacted_when_rendered_for_sending() {
        let ctx = Context {
            cwd: "/app".into(),
            project: None,
            recent_commands: vec!["export GITHUB_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz".into()],
        };
        let r = redact(&ctx.render());
        assert!(!r.text.contains("ghp_abc"));
        assert_eq!(r.hidden, 1);
    }

    #[test]
    fn money_is_short() {
        assert_eq!(usd(0.0042), "0,004 $");
        assert_eq!(usd(1.5), "1,50 $");
    }
}
