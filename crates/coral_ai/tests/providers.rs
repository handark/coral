//! Every provider end to end against a fake server on localhost: the
//! request Coral sends, the reply it reads and the fallback when a server
//! rejects the strict schema.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use coral_ai::{AiError, Context, Failure, Provider, Settings};
use serde_json::{Value, json};

type Seen = Arc<Mutex<Vec<(String, String, Value)>>>;

/// Serves `n` requests; `reply(path, body, index)` gives status and JSON.
fn serve(n: usize, reply: fn(&str, &Value, usize) -> (u16, Value)) -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let log = seen.clone();
    thread::spawn(move || {
        for (i, stream) in listener.incoming().take(n).enumerate() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
            let (mut len, mut auth) = (0, String::new());
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                if h.trim().is_empty() {
                    break;
                }
                let (k, v) = h.split_once(':').unwrap();
                match k.to_ascii_lowercase().as_str() {
                    "content-length" => len = v.trim().parse().unwrap(),
                    "authorization" | "x-goog-api-key" => auth = v.trim().to_owned(),
                    _ => {}
                }
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let (status, out) = reply(&path, &body, i);
            log.lock().unwrap().push((path, auth, body));
            let out = out.to_string();
            write!(
                stream,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                out.len()
            )
            .unwrap();
        }
    });
    (addr, seen)
}

fn settings(provider: Provider, base_url: &str, model: &str) -> Settings {
    Settings {
        provider,
        base_url: base_url.into(),
        fast_model: model.into(),
        smart_model: model.into(),
        monthly_limit_usd: 1000.0,
        excluded_dirs: Vec::new(),
    }
}

fn ctx() -> Context {
    Context {
        cwd: "~/app".into(),
        project: None,
        recent_commands: vec![],
    }
}

fn setup_env() {
    let dir = std::env::temp_dir().join(format!("coral-ai-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: set once, before any request, by every test the same way.
    unsafe {
        std::env::set_var("CORAL_AI_USAGE_FILE", dir.join("usage.json"));
        std::env::set_var("OPENAI_API_KEY", "sk-test-openai");
        std::env::set_var("GEMINI_API_KEY", "test-gemini");
    }
}

#[test]
fn openai_sends_a_bearer_key_and_reads_the_command() {
    setup_env();
    let (url, seen) = serve(1, |_, _, _| {
        (
            200,
            json!({"model": "gpt-6-luna", "choices": [{"finish_reason": "stop", "message": {
                "content": "{\"command\": \"du -sh *\", \"explanation\": \"Tamaño de cada cosa.\"}"}}],
                "usage": {"prompt_tokens": 100, "completion_tokens": 20}}),
        )
    });
    let a = coral_ai::command_for(
        &settings(Provider::OpenAi, &url, ""),
        &coral_ai::command_prompt(&ctx(), "qué ocupa más"),
    )
    .unwrap();
    assert_eq!(a.command, "du -sh *");
    assert_eq!(a.receipt.model, "gpt-6-luna");
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].0, "/chat/completions");
    assert_eq!(seen[0].1, "Bearer sk-test-openai");
    assert_eq!(seen[0].2["model"], "gpt-6-luna");
    assert_eq!(seen[0].2["response_format"]["type"], "json_schema");
}

#[test]
fn compatible_server_that_rejects_the_schema_still_answers() {
    setup_env();
    let (url, seen) = serve(2, |_, body, _| {
        if body["response_format"]["type"] == "json_schema" {
            (
                400,
                json!({"error": {"message": "response_format not supported"}}),
            )
        } else {
            (
                200,
                json!({"choices": [{"finish_reason": "stop", "message": {
                    "content": "```json\n{\"explanation\": \"Falta el paquete.\", \"fixed_command\": \"npm install\"}\n```"}}]}),
            )
        }
    });
    let f = Failure {
        command: "npm run dev".into(),
        exit: 1,
        output: "Error: Cannot find module 'vite'".into(),
    };
    let e = coral_ai::explain(
        &settings(Provider::Compatible, &url, "qwen3"),
        &coral_ai::explain_prompt(&ctx(), &f),
    )
    .unwrap();
    assert_eq!(e.fixed_command, "npm install");
    assert_eq!(e.receipt.cost_usd, 0.0);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].2["response_format"]["type"], "json_object");
    assert!(seen[1].1.is_empty(), "no key was configured, none is sent");
}

#[test]
fn gemini_uses_its_endpoint_and_key_header() {
    setup_env();
    let (url, seen) = serve(1, |_, _, _| {
        (
            200,
            json!({"modelVersion": "gemini-3.5-flash-lite", "candidates": [{"finishReason": "STOP",
                "content": {"parts": [{"text": "{\"command\": \"ls -la\", \"explanation\": \"Lista todo.\"}"}]}}],
                "usageMetadata": {"promptTokenCount": 50, "candidatesTokenCount": 10}}),
        )
    });
    let a = coral_ai::command_for(
        &settings(Provider::Gemini, &url, ""),
        &coral_ai::command_prompt(&ctx(), "lista todo"),
    )
    .unwrap();
    assert_eq!(a.command, "ls -la");
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen[0].0,
        "/v1beta/models/gemini-3.5-flash-lite:generateContent"
    );
    assert_eq!(seen[0].1, "test-gemini");
}

#[test]
fn ollama_picks_the_installed_model_and_costs_nothing() {
    setup_env();
    let (url, seen) = serve(2, |path, _, _| {
        if path == "/api/tags" {
            (200, json!({"models": [{"name": "qwen3:8b"}]}))
        } else {
            (
                200,
                json!({"model": "qwen3:8b", "message": {"content":
                    "{\"command\": \"pwd\", \"explanation\": \"La carpeta actual.\"}"},
                    "done_reason": "stop", "prompt_eval_count": 80, "eval_count": 12}),
            )
        }
    });
    let a = coral_ai::command_for(
        &settings(Provider::Ollama, &url, ""),
        &coral_ai::command_prompt(&ctx(), "dónde estoy"),
    )
    .unwrap();
    assert_eq!(a.command, "pwd");
    assert_eq!(a.receipt.cost_usd, 0.0);
    let seen = seen.lock().unwrap();
    assert_eq!(seen[1].0, "/api/chat");
    assert_eq!(seen[1].2["model"], "qwen3:8b");
}

#[test]
fn ollama_closed_says_how_to_open_it() {
    setup_env();
    // Nothing listens on port 9 (discard) on macOS.
    let e = coral_ai::command_for(
        &settings(Provider::Ollama, "http://127.0.0.1:9", "llama3"),
        &coral_ai::command_prompt(&ctx(), "x"),
    )
    .unwrap_err();
    assert!(
        matches!(&e, AiError::Http(m) if m.contains("ollama serve")),
        "{e}"
    );
}

#[test]
fn compatible_without_an_address_asks_for_one() {
    coral_i18n::set_for_thread(coral_i18n::Lang::Es);
    setup_env();
    let e = coral_ai::command_for(
        &settings(Provider::Compatible, "", "m"),
        &coral_ai::command_prompt(&ctx(), "x"),
    )
    .unwrap_err();
    assert!(
        matches!(&e, AiError::Setup(m) if m.contains("dirección")),
        "{e}"
    );
}

/// Needs a keychain of its own in CORAL_KEYCHAIN_FILE, never the user's:
/// `cargo test -p coral_ai -- --ignored keychain`.
#[test]
#[ignore]
fn keys_go_to_the_keychain_and_back() {
    use coral_ai::KeySource;
    assert!(std::env::var("CORAL_KEYCHAIN_FILE").is_ok_and(|f| !f.is_empty()));
    let p = Provider::Compatible;
    assert_eq!(coral_ai::key_source(p), KeySource::Missing);
    for key in ["sk-prueba-1", "sk-prueba-2_$x`y"] {
        coral_ai::save_key(p, key).unwrap();
        assert_eq!(coral_ai::key_source(p), KeySource::Keychain);
        assert_eq!(coral_ai::api_key(p).as_deref(), Some(key));
    }
}
