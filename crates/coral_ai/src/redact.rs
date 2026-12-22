//! Hides secrets before anything leaves the Mac: API keys, tokens,
//! passwords in URLs and `NAME=value` lines whose name sounds secret.

use std::sync::OnceLock;

use regex::{Captures, Regex};

pub fn mask() -> &'static str {
    coral_i18n::t!("ai.mask")
}

/// Text with its secrets replaced, and how many were found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redacted {
    pub text: String,
    pub hidden: usize,
}

struct Rule {
    re: Regex,
    /// Capture group to replace; 0 is the whole match.
    group: usize,
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let r = |pattern: &str, group: usize| Rule {
            re: Regex::new(pattern).expect("valid redaction pattern"),
            group,
        };
        vec![
            // Whole private keys.
            r(
                r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?(-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)",
                0,
            ),
            // Tokens with a known shape, wherever they appear.
            r(
                concat!(
                    r"\b(",
                    r"sk-ant-[A-Za-z0-9_\-]{10,}",
                    r"|sk-(?:proj-|svcacct-)?[A-Za-z0-9_\-]{20,}",
                    r"|gh[pousr]_[A-Za-z0-9]{20,}",
                    r"|github_pat_[A-Za-z0-9_]{20,}",
                    r"|glpat-[A-Za-z0-9_\-]{20,}",
                    r"|xox[abposr]-[A-Za-z0-9\-]{10,}",
                    r"|(?:AKIA|ASIA)[0-9A-Z]{16}",
                    r"|AIza[0-9A-Za-z_\-]{30,}",
                    r"|(?:sk|rk|pk)_(?:live|test)_[0-9A-Za-z]{10,}",
                    r"|whsec_[0-9A-Za-z]{10,}",
                    r"|npm_[A-Za-z0-9]{30,}",
                    r"|hf_[A-Za-z0-9]{30,}",
                    r"|SG\.[A-Za-z0-9_\-]{16,}\.[A-Za-z0-9_\-]{16,}",
                    r"|eyJ[A-Za-z0-9_\-]{8,}\.eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}",
                    r")"
                ),
                1,
            ),
            // user:password@host in URLs.
            r(r"\b[a-zA-Z][a-zA-Z0-9+.\-]*://[^\s:/@]+:([^\s@/]+)@", 1),
            // Authorization: Bearer xyz, x-api-key: xyz.
            r(
                r#"(?i)\b(?:authorization|proxy-authorization|x-api-key|api-key|x-auth-token)\s*[:=]\s*["']?(?:bearer\s+|basic\s+|token\s+)?([^\s"',;]+)"#,
                1,
            ),
            r(r"(?i)\bbearer\s+([A-Za-z0-9._~+/=\-]{12,})", 1),
            // --password=xyz, --token xyz.
            r(
                r#"(?i)--(?:password|passwd|token|secret|api-?key|access-key|secret-key)(?:=|\s+)("[^"]*"|'[^']*'|[^\s]+)"#,
                1,
            ),
            // NAME=value where NAME sounds secret (env files, exports, YAML).
            r(
                concat!(
                    r#"(?i)\b[A-Z0-9_.\-]*(?:SECRET|TOKEN|PASSWORD|PASSWD|PWD|API_?KEY|PRIVATE_?KEY"#,
                    r#"|ACCESS_?KEY|AUTH_?KEY|CREDENTIALS?|DATABASE_URL|DB_URL|DSN|CONNECTION_?STRING"#,
                    r#"|COOKIE|SESSION_?KEY|SALT|WEBHOOK_?URL)[A-Z0-9_.\-]*["']?\s*[:=]\s*"#,
                    r#"("[^"\n]+"|'[^'\n]+'|[^\s"',;}]+)"#
                ),
                1,
            ),
        ]
    })
}

/// `text` with every secret replaced by [`mask`].
pub fn redact(text: &str) -> Redacted {
    let mut out = text.to_owned();
    let mut hidden = 0;
    for rule in rules() {
        let replaced = rule.re.replace_all(&out, |c: &Captures| {
            let whole = c.get(0).expect("group 0");
            let Some(target) = c.get(rule.group) else {
                return whole.as_str().to_owned();
            };
            if target.as_str() == mask() || target.as_str().trim_matches(['"', '\'']) == mask() {
                return whole.as_str().to_owned();
            }
            hidden += 1;
            let start = target.start() - whole.start();
            let end = target.end() - whole.start();
            let w = whole.as_str();
            format!("{}{}{}", &w[..start], mask(), &w[end..])
        });
        out = replaced.into_owned();
    }
    Redacted { text: out, hidden }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (text, the secret that must not survive).
    const LEAKS: &[(&str, &str)] = &[
        (
            "export ANTHROPIC_API_KEY=sk-ant-api03-AbCdEf123456_xyz",
            "AbCdEf123456_xyz",
        ),
        (
            "key is sk-ant-api03-ZZZZZZZZZZZZ in the log",
            "ZZZZZZZZZZZZ",
        ),
        (
            "OPENAI_API_KEY=\"sk-proj-abcdefghijklmnopqrstuv\"",
            "abcdefghijklmnopqrstuv",
        ),
        (
            "remote: ghp_0123456789abcdefghijABCDEFGHIJ",
            "0123456789abcdefghij",
        ),
        (
            "github_pat_11ABCDEFG0123456789_abcdefghijklmnop",
            "11ABCDEFG0123456789",
        ),
        ("glpat-xxxxxxxxxxxxxxxxxxxx1", "xxxxxxxxxxxxxxxxxxxx1"),
        ("SLACK=xoxb-1234567890-abcdefghij", "1234567890-abcdefghij"),
        (
            "aws_access_key_id = AKIAIOSFODNN7EXAMPLE",
            "IOSFODNN7EXAMPLE",
        ),
        (
            "aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            "wJalrXUtnFEMI",
        ),
        (
            "maps AIzaSyA-1234567890abcdefghijklmnopqrstu",
            "1234567890abcdefghij",
        ),
        (
            "STRIPE=sk_live_51H8abcdefghijklmnop",
            "51H8abcdefghijklmnop",
        ),
        ("whsec_abcdefghijklmnop1234", "abcdefghijklmnop1234"),
        (
            "//registry.npmjs.org/:_authToken=npm_abcdefghijklmnopqrstuvwxyz0123456789",
            "abcdefghijklmnopqrstuvwxyz0123",
        ),
        (
            "SG.abcdefghijklmnopqr.stuvwxyzABCDEFGHIJKLMN",
            "stuvwxyzABCDEFGHIJKLMN",
        ),
        (
            "token eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
            "dozjgNryP4J3jVmNHl0w5N",
        ),
        (
            "DATABASE_URL=postgres://admin:s3cr3tP4ss@db.example.com:5432/app",
            "s3cr3tP4ss",
        ),
        (
            "connecting to mongodb+srv://user:hunter2hunter2@cluster0.mongodb.net",
            "hunter2hunter2",
        ),
        ("redis://default:redispass99@localhost:6379", "redispass99"),
        (
            "curl -H 'Authorization: Bearer abc123def456ghi789' https://x",
            "abc123def456ghi789",
        ),
        (
            "curl -H \"x-api-key: verysecretkey123\" https://x",
            "verysecretkey123",
        ),
        (
            "Authorization: Basic dXNlcjpwYXNzd29yZA==",
            "dXNlcjpwYXNzd29yZA",
        ),
        ("mysql -u root --password=rootpass123 db", "rootpass123"),
        ("tool login --token 'tok_abc_123456'", "tok_abc_123456"),
        ("JWT_SECRET=supersecretvalue", "supersecretvalue"),
        ("  DB_PASSWORD: \"p@ss w0rd!\"", "p@ss w0rd!"),
        ("NEXTAUTH_SECRET='abc def ghi'", "abc def ghi"),
        ("client_secret: 9f8e7d6c5b4a", "9f8e7d6c5b4a"),
        (
            "{\"apiKey\": \"live_abcdef1234567890\"}",
            "live_abcdef1234567890",
        ),
        (
            "SESSION_KEY=0123456789abcdef0123456789abcdef",
            "0123456789abcdef0123456789abcdef",
        ),
        (
            "SENTRY_DSN=https://abc123@o1.ingest.sentry.io/1",
            "abc123@o1",
        ),
        (
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA7\nabc\n-----END RSA PRIVATE KEY-----",
            "MIIEowIBAAKCAQEA7",
        ),
        (
            "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAA\n(truncated output",
            "b3BlbnNzaC1rZXktdjEAAAA",
        ),
        (
            "SLACK_WEBHOOK_URL=https://hooks.slack.com/services/T000/B000/XXXX",
            "hooks.slack.com/services/T000",
        ),
        (
            "Set-Cookie: session=abc; COOKIE_SECRET=cookiesecret42",
            "cookiesecret42",
        ),
    ];

    #[test]
    fn secrets_never_survive() {
        let mut leaks = Vec::new();
        for (text, secret) in LEAKS {
            let r = redact(text);
            if r.text.contains(secret) || r.hidden == 0 {
                leaks.push(format!("{text:?} → {:?}", r.text));
            }
        }
        assert!(leaks.is_empty(), "fugas:\n{}", leaks.join("\n"));
    }

    #[test]
    fn ordinary_text_is_left_alone() {
        for text in [
            "npm run build",
            "git commit -m 'fix token parsing in lexer'",
            "PATH=/usr/local/bin:/usr/bin",
            "error TS2304: Cannot find name 'password'.",
            "Compiled successfully in 2.4s",
            "ls -la ~/Documents/GitHub",
            "https://github.com/handark/coral/pull/12",
            "cd nexafirma && pnpm dev",
            "warning: unused variable `secret_count`",
            "NODE_ENV=production",
        ] {
            let r = redact(text);
            assert_eq!(r.text, text);
            assert_eq!(r.hidden, 0, "{text}");
        }
    }

    #[test]
    fn keeps_names_and_counts() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        let r = redact("API_TOKEN=abc\nDB_PASSWORD=xyz\n");
        assert_eq!(r.text, "API_TOKEN=[oculto]\nDB_PASSWORD=[oculto]\n");
        assert_eq!(r.hidden, 2);
        // Running twice hides nothing more.
        assert_eq!(redact(&r.text).hidden, 0);
    }
}
