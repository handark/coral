//! Who answers: Claude, OpenAI, Gemini, any OpenAI-compatible server
//! (OpenRouter, Groq, LM Studio…) or Ollama on this Mac.
//!
//! Each one gets the same question, a JSON schema for the answer, and
//! returns text that should parse as that JSON. Building the request and
//! reading the reply are plain functions so tests need no network.

use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Anthropic,
    OpenAi,
    Gemini,
    /// Any server that speaks OpenAI's Chat Completions.
    Compatible,
    /// Models on this Mac: free, nothing leaves the machine.
    Ollama,
}

/// Which of the two configured models a question uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Fast,
    Smart,
}

impl Provider {
    /// The value of `provider` in `[ai]`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "anthropic" | "claude" => Some(Self::Anthropic),
            "openai" => Some(Self::OpenAi),
            "gemini" | "google" => Some(Self::Gemini),
            "openai-compatible" | "compatible" | "openai_compatible" => Some(Self::Compatible),
            "ollama" => Some(Self::Ollama),
            _ => None,
        }
    }

    /// The values `parse` accepts, for error messages and the template.
    pub const NAMES: &'static str = "anthropic, openai, gemini, openai-compatible u ollama";

    /// How the UI names it: «Preguntando a Claude…».
    pub fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "Claude",
            Self::OpenAi => "OpenAI",
            Self::Gemini => "Gemini",
            Self::Compatible => "la IA",
            Self::Ollama => "Ollama",
        }
    }

    /// Models used when `fast_model` / `smart_model` are empty. Ollama
    /// has none: it uses whatever is installed.
    pub fn default_model(self, tier: Tier) -> &'static str {
        match (self, tier) {
            (Self::Anthropic, Tier::Fast) => "claude-haiku-5-5",
            (Self::Anthropic, Tier::Smart) => "claude-sonnet-5-5",
            (Self::OpenAi, Tier::Fast) => "gpt-6-luna",
            (Self::OpenAi, Tier::Smart) => "gpt-6.2-sol",
            (Self::Gemini, Tier::Fast) => "gemini-3.5-flash-lite",
            (Self::Gemini, Tier::Smart) => "gemini-4-hydrogen",
            (Self::Compatible | Self::Ollama, _) => "",
        }
    }

    /// Whether a model name belongs to another provider's family (a config
    /// that kept `claude-…` after switching to OpenAI, say).
    pub fn foreign_model(self, model: &str) -> bool {
        let claude = model.starts_with("claude-");
        let gpt = model.starts_with("gpt-") || model.starts_with("o3") || model.starts_with("o4");
        let gemini = model.starts_with("gemini-");
        match self {
            Self::Anthropic => gpt || gemini,
            Self::OpenAi => claude || gemini,
            Self::Gemini => claude || gpt,
            Self::Compatible | Self::Ollama => false,
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::Anthropic => "https://api.anthropic.com",
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com",
            Self::Compatible => "",
            Self::Ollama => "http://localhost:11434",
        }
    }

    /// Keychain account under the «Coral» service. `anthropic-api-key` is
    /// the one Coral always used.
    pub fn keychain_account(self) -> Option<&'static str> {
        match self {
            Self::Anthropic => Some("anthropic-api-key"),
            Self::OpenAi => Some("openai-api-key"),
            Self::Gemini => Some("gemini-api-key"),
            Self::Compatible => Some("openai-compatible-api-key"),
            Self::Ollama => None,
        }
    }

    /// Environment variables checked before the Keychain.
    pub fn env_vars(self) -> &'static [&'static str] {
        match self {
            Self::Anthropic => &["ANTHROPIC_API_KEY"],
            Self::OpenAi => &["OPENAI_API_KEY"],
            Self::Gemini => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
            Self::Compatible => &["CORAL_AI_API_KEY"],
            Self::Ollama => &[],
        }
    }

    /// Without a key nothing is sent. Compatible servers may not need one
    /// (LM Studio); Ollama never does.
    pub fn needs_key(self) -> bool {
        matches!(self, Self::Anthropic | Self::OpenAi | Self::Gemini)
    }

    /// Where to create a key, for the setup panel.
    pub fn key_url(self) -> &'static str {
        match self {
            Self::Anthropic => "console.anthropic.com",
            Self::OpenAi => "platform.openai.com/api-keys",
            Self::Gemini => "aistudio.google.com/apikey",
            Self::Compatible => "la web de tu proveedor",
            Self::Ollama => "",
        }
    }
}

/// One HTTP request, ready to send.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Value,
}

/// What came back, whoever answered.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub text: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub refused: bool,
    pub truncated: bool,
}

/// Shapes of the request, tried in order: some servers reject a strict
/// schema, so a 400 falls back to plain JSON mode (the schema is in the
/// prompt too) and then to no format at all.
pub fn attempts(p: Provider) -> usize {
    match p {
        Provider::Anthropic => 1,
        Provider::OpenAi | Provider::Gemini | Provider::Ollama => 2,
        Provider::Compatible => 3,
    }
}

const MAX_TOKENS: u32 = 4096;
const ANTHROPIC_VERSION: &str = "2026-10-21";

pub struct Ask<'a> {
    pub provider: Provider,
    pub base_url: &'a str,
    pub key: Option<&'a str>,
    pub model: &'a str,
    pub system: &'a str,
    pub user: &'a str,
    pub schema: &'a Value,
    /// 0 is the strictest shape; see [`attempts`].
    pub attempt: usize,
}

fn join(base: &str, path: &str) -> String {
    format!("{}{path}", base.trim_end_matches('/'))
}

/// Claude reads the schema from `output_config`; the others also get it
/// in the prompt, which keeps the answer in shape on servers that ignore
/// the format field.
fn user_with_schema(a: &Ask) -> String {
    if a.provider == Provider::Anthropic {
        a.user.to_owned()
    } else {
        format!(
            "{}\n\nResponde solo con un objeto JSON, sin texto alrededor, que cumpla este esquema:\n{}",
            a.user, a.schema
        )
    }
}

pub fn build(a: &Ask) -> Request {
    let user = user_with_schema(a);
    let bearer = || {
        a.key
            .map(|k| ("authorization", format!("Bearer {k}")))
            .into_iter()
            .collect::<Vec<_>>()
    };
    match a.provider {
        Provider::Anthropic => {
            let mut body = json!({
                "model": a.model,
                "max_tokens": MAX_TOKENS,
                "system": a.system,
                "messages": [{"role": "user", "content": user}],
                "output_config": {
                    "effort": "low",
                    "format": {"type": "json_schema", "schema": a.schema}
                }
            });
            let mut headers = vec![
                ("x-api-key", a.key.unwrap_or_default().to_owned()),
                ("anthropic-version", ANTHROPIC_VERSION.to_owned()),
            ];
            if anthropic_fallbacks(a.model) {
                body["fallbacks"] = json!("default");
                headers.push(("anthropic-beta", "server-side-fallback-2026-07-01".into()));
            }
            Request {
                url: join(a.base_url, "/v1/messages"),
                headers,
                body,
            }
        }
        Provider::OpenAi | Provider::Compatible => {
            let mut body = json!({
                "model": a.model,
                "messages": [
                    {"role": "system", "content": a.system},
                    {"role": "user", "content": user}
                ]
            });
            // OpenAI's own API wants the newer name; most compatible
            // servers still read `max_tokens`.
            if a.provider == Provider::OpenAi {
                body["max_completion_tokens"] = json!(MAX_TOKENS);
            } else {
                body["max_tokens"] = json!(MAX_TOKENS);
            }
            match a.attempt {
                0 => {
                    body["response_format"] = json!({
                        "type": "json_schema",
                        "json_schema": {"name": "respuesta", "schema": a.schema, "strict": true}
                    })
                }
                1 => body["response_format"] = json!({"type": "json_object"}),
                _ => {}
            }
            Request {
                url: join(a.base_url, "/chat/completions"),
                headers: bearer(),
                body,
            }
        }
        Provider::Gemini => {
            let mut config = json!({
                "responseMimeType": "application/json",
                "maxOutputTokens": MAX_TOKENS
            });
            if a.attempt == 0 {
                config["responseJsonSchema"] = a.schema.clone();
            }
            Request {
                url: join(
                    a.base_url,
                    &format!("/v1beta/models/{}:generateContent", a.model),
                ),
                headers: vec![("x-goog-api-key", a.key.unwrap_or_default().to_owned())],
                body: json!({
                    "systemInstruction": {"parts": [{"text": a.system}]},
                    "contents": [{"role": "user", "parts": [{"text": user}]}],
                    "generationConfig": config
                }),
            }
        }
        Provider::Ollama => {
            let format = if a.attempt == 0 {
                a.schema.clone()
            } else {
                json!("json")
            };
            Request {
                url: join(a.base_url, "/api/chat"),
                headers: Vec::new(),
                body: json!({
                    "model": a.model,
                    "stream": false,
                    "format": format,
                    "messages": [
                        {"role": "system", "content": a.system},
                        {"role": "user", "content": user}
                    ],
                    "options": {"num_predict": MAX_TOKENS}
                }),
            }
        }
    }
}

/// Claude models that take server-side fallbacks when a safety check
/// declines.
fn anthropic_fallbacks(model: &str) -> bool {
    model.starts_with("claude-sonnet-5-5")
        || model.starts_with("claude-opus-5")
        || model.starts_with("claude-fable-5")
}

fn u(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

/// Reads a 200 reply.
pub fn parse(p: Provider, model: &str, v: &Value) -> Reply {
    let model = |m: &Value| m.as_str().unwrap_or(model).to_owned();
    match p {
        Provider::Anthropic => Reply {
            text: v["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect(),
            model: model(&v["model"]),
            input_tokens: u(&v["usage"]["input_tokens"])
                + u(&v["usage"]["cache_creation_input_tokens"]),
            output_tokens: u(&v["usage"]["output_tokens"]),
            refused: v["stop_reason"] == "refusal",
            truncated: v["stop_reason"] == "max_tokens",
        },
        Provider::OpenAi | Provider::Compatible => {
            let choice = &v["choices"][0];
            let msg = &choice["message"];
            Reply {
                text: msg["content"].as_str().unwrap_or("").to_owned(),
                model: model(&v["model"]),
                input_tokens: u(&v["usage"]["prompt_tokens"]),
                output_tokens: u(&v["usage"]["completion_tokens"]),
                refused: msg["refusal"].as_str().is_some_and(|r| !r.is_empty())
                    || choice["finish_reason"] == "content_filter",
                truncated: choice["finish_reason"] == "length",
            }
        }
        Provider::Gemini => {
            let cand = &v["candidates"][0];
            let finish = cand["finishReason"].as_str().unwrap_or("");
            Reply {
                text: cand["content"]["parts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| p["thought"] != true)
                    .filter_map(|p| p["text"].as_str())
                    .collect(),
                model: model(&v["modelVersion"]),
                input_tokens: u(&v["usageMetadata"]["promptTokenCount"]),
                output_tokens: u(&v["usageMetadata"]["candidatesTokenCount"])
                    + u(&v["usageMetadata"]["thoughtsTokenCount"]),
                refused: v["promptFeedback"]["blockReason"].is_string()
                    || matches!(
                        finish,
                        "SAFETY" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "SPII" | "RECITATION"
                    ),
                truncated: finish == "MAX_TOKENS",
            }
        }
        Provider::Ollama => Reply {
            text: v["message"]["content"].as_str().unwrap_or("").to_owned(),
            model: model(&v["model"]),
            input_tokens: u(&v["prompt_eval_count"]),
            output_tokens: u(&v["eval_count"]),
            refused: false,
            truncated: v["done_reason"] == "length",
        },
    }
}

/// The JSON object in a reply that may wrap it in ```json fences or a
/// sentence (models in plain JSON mode sometimes do).
pub fn extract_json(text: &str) -> Option<Value> {
    let t = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Some(v);
    }
    let start = t.find('{')?;
    let end = t.rfind('}')?;
    serde_json::from_str(t.get(start..=end)?).ok()
}

/// The message for a failed request, in the provider's words.
pub fn http_message(p: Provider, status: u16, v: &Value, model: &str) -> String {
    let detail = v["error"]["message"]
        .as_str()
        .or_else(|| v["error"].as_str())
        .unwrap_or("");
    let who = p.label();
    match (p, status) {
        (Provider::Ollama, 404) => {
            format!("Ollama no tiene el modelo «{model}». Descárgalo con `ollama pull {model}`.")
        }
        (_, 401) => format!("{who} no acepta la API key; revísala"),
        (_, 403) => "Tu cuenta no tiene permiso para este modelo".into(),
        (_, 404) => format!("Modelo «{model}» no encontrado. {detail}"),
        (_, 429) => "Demasiadas peticiones o sin saldo; prueba en un momento".into(),
        (_, 500..=599) => format!("{who} no está disponible ahora; prueba en un momento"),
        _ => format!("Error {status}: {detail}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(p: Provider, attempt: usize) -> Request {
        let schema = json!({"type": "object"});
        build(&Ask {
            provider: p,
            base_url: p.default_base_url(),
            key: Some("k"),
            model: p.default_model(Tier::Fast),
            system: "sys",
            user: "hola",
            schema: &schema,
            attempt,
        })
    }

    #[test]
    fn providers_parse_from_config_names() {
        assert_eq!(Provider::parse(""), Some(Provider::Anthropic));
        assert_eq!(Provider::parse("OpenAI"), Some(Provider::OpenAi));
        assert_eq!(Provider::parse("google"), Some(Provider::Gemini));
        assert_eq!(
            Provider::parse("openai-compatible"),
            Some(Provider::Compatible)
        );
        assert_eq!(Provider::parse("ollama"), Some(Provider::Ollama));
        assert_eq!(Provider::parse("mistral"), None);
    }

    #[test]
    fn anthropic_keeps_its_request() {
        let r = ask(Provider::Anthropic, 0);
        assert_eq!(r.url, "https://api.anthropic.com/v1/messages");
        assert_eq!(r.body["output_config"]["format"]["type"], "json_schema");
        assert_eq!(r.body["messages"][0]["content"], "hola");
        assert!(r.headers.iter().any(|(h, v)| *h == "x-api-key" && v == "k"));
    }

    #[test]
    fn openai_asks_for_a_strict_schema_then_json_mode() {
        let r = ask(Provider::OpenAi, 0);
        assert_eq!(r.url, "https://api.openai.com/v1/chat/completions");
        assert_eq!(r.body["response_format"]["type"], "json_schema");
        assert_eq!(r.body["max_completion_tokens"], 4096);
        assert_eq!(r.body["messages"][0]["role"], "system");
        assert!(r.headers.contains(&("authorization", "Bearer k".into())));
        assert_eq!(
            ask(Provider::OpenAi, 1).body["response_format"]["type"],
            "json_object"
        );
    }

    #[test]
    fn compatible_servers_use_their_base_url_and_may_go_without_a_key() {
        let schema = json!({"type": "object"});
        let r = build(&Ask {
            provider: Provider::Compatible,
            base_url: "http://localhost:1234/v1/",
            key: None,
            model: "qwen",
            system: "s",
            user: "u",
            schema: &schema,
            attempt: 2,
        });
        assert_eq!(r.url, "http://localhost:1234/v1/chat/completions");
        assert!(r.headers.is_empty());
        assert!(r.body.get("response_format").is_none());
        assert_eq!(r.body["max_tokens"], 4096);
        assert!(
            r.body["messages"][1]["content"]
                .as_str()
                .unwrap()
                .contains("esquema")
        );
    }

    #[test]
    fn gemini_and_ollama_shapes() {
        let g = ask(Provider::Gemini, 0);
        assert!(
            g.url
                .ends_with("/v1beta/models/gemini-3.5-flash-lite:generateContent")
        );
        assert_eq!(
            g.body["generationConfig"]["responseJsonSchema"]["type"],
            "object"
        );
        assert!(
            ask(Provider::Gemini, 1).body["generationConfig"]
                .get("responseJsonSchema")
                .is_none()
        );
        let o = ask(Provider::Ollama, 0);
        assert_eq!(o.url, "http://localhost:11434/api/chat");
        assert_eq!(o.body["stream"], false);
        assert_eq!(o.body["format"]["type"], "object");
    }

    #[test]
    fn replies_are_read_from_each_shape() {
        let r = parse(
            Provider::OpenAi,
            "m",
            &json!({"model": "gpt-6-luna", "choices": [{"message": {"content": "{}"}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 3}}),
        );
        assert_eq!(
            (r.text.as_str(), r.input_tokens, r.output_tokens),
            ("{}", 10, 3)
        );
        let g = parse(
            Provider::Gemini,
            "m",
            &json!({"candidates": [{"content": {"parts": [{"text": "{\"a\":1}"}]}, "finishReason": "SAFETY"}],
                    "usageMetadata": {"promptTokenCount": 5, "candidatesTokenCount": 2, "thoughtsTokenCount": 4}}),
        );
        assert!(g.refused);
        assert_eq!(g.output_tokens, 6);
        assert_eq!(g.model, "m");
        let o = parse(
            Provider::Ollama,
            "llama",
            &json!({"message": {"content": "x"}, "done_reason": "length", "eval_count": 7}),
        );
        assert!(o.truncated);
        assert_eq!(o.output_tokens, 7);
    }

    #[test]
    fn json_is_found_inside_fences_and_sentences() {
        assert_eq!(extract_json("{\"a\":1}").unwrap()["a"], 1);
        assert_eq!(extract_json("```json\n{\"a\":2}\n```").unwrap()["a"], 2);
        assert_eq!(extract_json("Claro: {\"a\":3} listo").unwrap()["a"], 3);
        assert!(extract_json("nada").is_none());
    }

    #[test]
    fn models_from_another_provider_are_spotted() {
        assert!(Provider::OpenAi.foreign_model("claude-haiku-5-5"));
        assert!(Provider::Anthropic.foreign_model("gemini-4-hydrogen"));
        assert!(!Provider::Compatible.foreign_model("claude-haiku-5-5"));
        assert!(!Provider::OpenAi.foreign_model("gpt-6-luna"));
    }
}
