//! Claude for Coral.
//!
//! Three questions, each one request to the Messages API with a JSON
//! schema for the answer:
//! - a command from plain language (`# busca los .log grandes`);
//! - why a command failed, and the fixed command;
//! - how to start a project the local detector does not know.
//!
//! Nothing is sent without an API key, everything sent goes through
//! [`redact`] first, folders can be excluded, and a monthly limit stops
//! requests once reached. Rust has no official Anthropic SDK, so this
//! speaks plain HTTP.

pub mod redact;
pub mod usage;

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

pub use redact::{Redacted, redact};

const URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2026-10-21";
/// Keychain item holding the key: service and account.
pub const KEYCHAIN_SERVICE: &str = "Coral";
pub const KEYCHAIN_ACCOUNT: &str = "anthropic-api-key";

/// What the user chose in `[ai]` of the config file.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Commands and project steps: quick answers.
    pub fast_model: String,
    /// Error explanations: more careful answers.
    pub smart_model: String,
    pub monthly_limit_usd: f64,
    /// Folders (and everything under them) never sent.
    pub excluded_dirs: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fast_model: "claude-haiku-5-5".into(),
            smart_model: "claude-sonnet-5-5".into(),
            monthly_limit_usd: 5.0,
            excluded_dirs: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AiError {
    /// No key in the environment or the Keychain.
    NoKey,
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
            AiError::NoKey => write!(f, "Falta tu API key de Claude"),
            AiError::OverBudget { spent, limit } => write!(
                f,
                "Llegaste al límite de este mes ({} de {})",
                usd(*spent),
                usd(*limit)
            ),
            AiError::Excluded => write!(f, "Esta carpeta está excluida de la IA"),
            AiError::Http(m) => write!(f, "{m}"),
            AiError::Refused => write!(f, "Claude no quiso responder a esto"),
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

/// The key from `ANTHROPIC_API_KEY`, else from the macOS Keychain.
pub fn api_key() -> Option<String> {
    if let Ok(k) = std::env::var("ANTHROPIC_API_KEY")
        && !k.trim().is_empty()
    {
        return Some(k.trim().to_owned());
    }
    let out = std::process::Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            KEYCHAIN_ACCOUNT,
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
pub fn keychain_setup_command() -> String {
    format!("security add-generic-password -U -s {KEYCHAIN_SERVICE} -a {KEYCHAIN_ACCOUNT} -w")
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
        &settings.fast_model,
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
        &settings.smart_model,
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
        &settings.fast_model,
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

/// The request body. Kept apart so tests can check it without a network.
pub fn request_body(model: &str, user: &str, schema: Value) -> Value {
    let mut body = json!({
        "model": model,
        "max_tokens": 4096,
        "system": SYSTEM,
        "messages": [{"role": "user", "content": user}],
        "output_config": {
            "effort": "low",
            "format": {"type": "json_schema", "schema": schema}
        }
    });
    if uses_fallbacks(model) {
        body["fallbacks"] = json!("default");
    }
    body
}

/// Models that take server-side fallbacks when a safety check declines.
fn uses_fallbacks(model: &str) -> bool {
    model.starts_with("claude-sonnet-5-5")
        || model.starts_with("claude-opus-5")
        || model.starts_with("claude-fable-5")
}

fn ask_json(
    settings: &Settings,
    model: &str,
    user: &str,
    schema: Value,
    hidden: usize,
    sent: Vec<String>,
) -> Result<(Value, Receipt), AiError> {
    let spent = usage::this_month();
    if spent >= settings.monthly_limit_usd {
        return Err(AiError::OverBudget {
            spent,
            limit: settings.monthly_limit_usd,
        });
    }
    let key = api_key().ok_or(AiError::NoKey)?;
    let body = request_body(model, user, schema);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(90)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut req = agent
        .post(URL)
        .header("x-api-key", &key)
        .header("anthropic-version", API_VERSION)
        .header("content-type", "application/json");
    if uses_fallbacks(model) {
        req = req.header("anthropic-beta", "server-side-fallback-2026-07-01");
    }
    let mut resp = req
        .send_json(&body)
        .map_err(|e| AiError::Http(format!("Sin conexión con Claude: {e}")))?;
    let status = resp.status().as_u16();
    let v: Value = resp
        .body_mut()
        .read_json()
        .map_err(|e| AiError::Http(format!("Respuesta ilegible ({status}): {e}")))?;
    if status != 200 {
        return Err(AiError::Http(http_message(status, &v)));
    }
    let used_model = v["model"].as_str().unwrap_or(model).to_owned();
    let cost = usage::cost(
        &used_model,
        v["usage"]["input_tokens"].as_u64().unwrap_or(0)
            + v["usage"]["cache_creation_input_tokens"]
                .as_u64()
                .unwrap_or(0),
        v["usage"]["output_tokens"].as_u64().unwrap_or(0),
    );
    let month = usage::add(cost);
    match v["stop_reason"].as_str() {
        Some("refusal") => return Err(AiError::Refused),
        Some("max_tokens") => return Err(AiError::BadAnswer("respuesta cortada".into())),
        _ => {}
    }
    let text = v["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect::<String>();
    let parsed: Value =
        serde_json::from_str(&text).map_err(|e| AiError::BadAnswer(e.to_string()))?;
    Ok((
        parsed,
        Receipt {
            model: used_model,
            cost_usd: cost,
            month_usd: month,
            hidden,
            sent,
        },
    ))
}

fn http_message(status: u16, v: &Value) -> String {
    let detail = v["error"]["message"].as_str().unwrap_or("");
    match status {
        401 => "Claude no acepta la API key; revísala".into(),
        403 => "Tu cuenta no tiene permiso para este modelo".into(),
        404 => format!("Modelo no encontrado. {detail}"),
        429 => "Demasiadas peticiones; prueba en un momento".into(),
        500..=599 => "Claude no está disponible ahora; prueba en un momento".into(),
        _ => format!("Error {status}: {detail}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_has_schema_effort_and_fallbacks_where_supported() {
        let schema = json!({"type": "object"});
        let b = request_body("claude-sonnet-5-5", "hola", schema.clone());
        assert_eq!(b["output_config"]["effort"], "low");
        assert_eq!(b["output_config"]["format"]["type"], "json_schema");
        assert_eq!(b["fallbacks"], "default");
        assert!(b.get("temperature").is_none());
        assert!(b.get("thinking").is_none());
        let b = request_body("claude-haiku-5-5", "hola", schema);
        assert!(b.get("fallbacks").is_none());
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
