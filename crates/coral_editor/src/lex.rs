//! A small shell lexer for highlighting, error marks and completion. It is
//! not a full zsh parser: it knows words, quotes, variables, operators,
//! redirections, comments and where a command name is expected.

use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Command,
    /// A command name that is not on PATH, nor an alias, function or builtin.
    UnknownCommand,
    Keyword,
    Arg,
    Flag,
    String,
    Variable,
    Operator,
    Redirect,
    Comment,
    Assignment,
    /// An unclosed quote, or a closing bracket without its opener.
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub range: Range<usize>,
    pub kind: Kind,
}

/// One shell word, with its text after removing quotes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub range: Range<usize>,
    pub text: String,
    /// Index inside its simple command: 0 is the command name.
    pub index: usize,
    /// Index of the first word of its simple command in `Lexed::words`.
    pub command_start: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Lexed {
    pub tokens: Vec<Token>,
    pub words: Vec<Word>,
    /// True when Enter should insert a newline rather than run it.
    pub incomplete: bool,
}

/// Every name the shell can run: PATH executables, aliases, functions and
/// builtins. Empty means "not known yet", and nothing is marked unknown.
#[derive(Clone, Debug, Default)]
pub struct CommandSet {
    names: HashSet<String>,
    /// The shell runs on another machine (ssh): paths are not on this disk.
    remote: bool,
}

pub const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "until", "case",
    "esac", "function", "select", "time", "coproc", "{", "}", "!", "[[", "]]",
];

/// Builtins zsh always has, so they are known before the shell reports.
const BUILTINS: &[&str] = &[
    "cd",
    "echo",
    "exit",
    "export",
    "source",
    ".",
    "alias",
    "unalias",
    "set",
    "unset",
    "eval",
    "exec",
    "pwd",
    "pushd",
    "popd",
    "dirs",
    "history",
    "fc",
    "jobs",
    "fg",
    "bg",
    "kill",
    "wait",
    "read",
    "print",
    "printf",
    "test",
    "[",
    "type",
    "which",
    "where",
    "whence",
    "builtin",
    "command",
    "hash",
    "rehash",
    "setopt",
    "unsetopt",
    "autoload",
    "bindkey",
    "zle",
    "zmodload",
    "typeset",
    "declare",
    "local",
    "readonly",
    "integer",
    "float",
    "return",
    "shift",
    "true",
    "false",
    "trap",
    "umask",
    "ulimit",
    "limit",
    "times",
    "let",
    "noglob",
    "nocorrect",
    "exec",
    "disown",
    "emulate",
    "functions",
    "getopts",
    "logout",
    "r",
    "unhash",
    "vared",
    "zstyle",
    "compdef",
    "compinit",
    "add-zsh-hook",
];

impl CommandSet {
    pub fn new(names: impl IntoIterator<Item = String>) -> Self {
        let mut names: HashSet<String> = names.into_iter().collect();
        if !names.is_empty() {
            names.extend(BUILTINS.iter().map(|s| s.to_string()));
        }
        Self {
            names,
            remote: false,
        }
    }

    /// The commands of a shell on another machine: paths typed there are
    /// never checked against this disk.
    pub fn remote(names: impl IntoIterator<Item = String>) -> Self {
        Self {
            remote: true,
            ..Self::new(names)
        }
    }

    pub fn is_remote(&self) -> bool {
        self.remote
    }

    /// Executables in every PATH folder.
    pub fn scan_path(path: &str) -> Vec<String> {
        use std::os::unix::fs::PermissionsExt;
        let mut out = Vec::new();
        for dir in path.split(':').filter(|d| !d.is_empty()) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                continue;
            };
            for e in rd.flatten() {
                let Ok(meta) = std::fs::metadata(e.path()) else {
                    continue;
                };
                if meta.is_file()
                    && meta.permissions().mode() & 0o111 != 0
                    && let Some(n) = e.file_name().to_str()
                {
                    out.push(n.to_owned());
                }
            }
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }

    /// `Some(false)` only when we are sure it cannot run.
    pub fn knows(&self, word: &str, cwd: &Path) -> Option<bool> {
        if word.is_empty() {
            return None;
        }
        if word.contains('/') {
            if self.remote {
                return None;
            }
            let p = expand_tilde(word);
            let p = if p.is_absolute() { p } else { cwd.join(p) };
            return Some(p.exists());
        }
        if self.names.is_empty() || word.contains(['$', '*', '?', '(', '`', '=']) {
            return None;
        }
        Some(self.names.contains(word) || KEYWORDS.contains(&word))
    }
}

pub fn expand_tilde(s: &str) -> std::path::PathBuf {
    if s == "~" {
        return dirs::home_dir().unwrap_or_default();
    }
    if let Some(rest) = s.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    std::path::PathBuf::from(s)
}

fn is_op_char(c: char) -> bool {
    matches!(c, '|' | '&' | ';' | '<' | '>' | '(' | ')')
}

/// Words after which a new command starts.
const COMMAND_PREFIXES: &[&str] = &[
    "then",
    "else",
    "elif",
    "do",
    "while",
    "until",
    "if",
    "!",
    "time",
    "sudo",
    "nohup",
    "exec",
    "command",
    "builtin",
    "noglob",
    "nocorrect",
    "env",
    "xargs",
    "watch",
    "{",
];

pub fn lex(text: &str, commands: &CommandSet, cwd: &Path) -> Lexed {
    let mut out = Lexed::default();
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut expect_cmd = true;
    let mut word_index = 0;
    let mut command_start = 0;
    let mut depth: i32 = 0; // ( ) { } and keyword blocks
    let mut after_redirect = false;
    let mut last_significant: Option<&str> = None;

    while i < text.len() {
        let c = text[i..].chars().next().unwrap_or(' ');
        if c == '\n' || c.is_whitespace() {
            if c == '\n' {
                expect_cmd = true;
                word_index = 0;
                command_start = out.words.len();
            }
            i += c.len_utf8();
            continue;
        }
        if c == '#' && (i == 0 || text[..i].ends_with(char::is_whitespace)) {
            let end = text[i..].find('\n').map_or(text.len(), |j| i + j);
            out.tokens.push(Token {
                range: i..end,
                kind: Kind::Comment,
            });
            i = end;
            continue;
        }
        if is_op_char(c) {
            // Redirections: [n]>, >>, <, <<, &>, >&n, <(...)
            let start = i;
            let mut j = i;
            let two = text.get(i..i + 2).unwrap_or("");
            let kind;
            if c == '>' || c == '<' || two == "&>" {
                while j < text.len() && matches!(bytes[j], b'>' | b'<' | b'&' | b'|') {
                    j += 1;
                }
                // >&2
                while j < text.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                kind = Kind::Redirect;
                after_redirect = true;
            } else {
                let op = ["&&", "||", ";;", "|&"].iter().find(|o| two == **o);
                j = i + op.map_or(1, |o| o.len());
                kind = Kind::Operator;
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                expect_cmd = c != ')';
                word_index = 0;
                command_start = out.words.len();
                last_significant = Some(if op.is_some() { "&&" } else { "|" });
            }
            out.tokens.push(Token {
                range: start..j,
                kind,
            });
            i = j;
            continue;
        }

        // A word: read until whitespace or an operator outside quotes.
        let start = i;
        let mut j = i;
        let mut unquoted = String::new();
        let mut parts: Vec<Token> = Vec::new();
        let mut plain_start = i;
        let mut open_quote = false;
        while j < text.len() {
            let ch = text[j..].chars().next().unwrap_or(' ');
            if ch.is_whitespace() || is_op_char(ch) {
                break;
            }
            match ch {
                '\\' => {
                    let next = text[j + 1..].chars().next();
                    if let Some(n) = next {
                        if n != '\n' {
                            unquoted.push(n);
                        }
                        j += 1 + n.len_utf8();
                    } else {
                        open_quote = true; // trailing backslash continues the line
                        j += 1;
                    }
                }
                '\'' | '"' | '`' => {
                    if plain_start < j {
                        parts.push(Token {
                            range: plain_start..j,
                            kind: Kind::Arg,
                        });
                    }
                    let q = ch;
                    let mut seg = j;
                    j += 1;
                    let mut closed = false;
                    while j < text.len() {
                        let d = text[j..].chars().next().unwrap_or(' ');
                        if d == '\\' && q != '\'' {
                            if let Some(n) = text[j + 1..].chars().next() {
                                unquoted.push(n);
                                j += 1 + n.len_utf8();
                            } else {
                                j += 1;
                            }
                            continue;
                        }
                        if d == q {
                            closed = true;
                            j += 1;
                            break;
                        }
                        if q == '"' && d == '$' {
                            let ve = var_end(text, j);
                            if ve > j + 1 {
                                if seg < j {
                                    parts.push(Token {
                                        range: seg..j,
                                        kind: Kind::String,
                                    });
                                }
                                parts.push(Token {
                                    range: j..ve,
                                    kind: Kind::Variable,
                                });
                                unquoted.push_str(&text[j..ve]);
                                j = ve;
                                seg = ve;
                                continue;
                            }
                        }
                        unquoted.push(d);
                        j += d.len_utf8();
                    }
                    if !closed {
                        open_quote = true;
                    }
                    if seg < j {
                        parts.push(Token {
                            range: seg..j,
                            kind: if closed { Kind::String } else { Kind::Error },
                        });
                    }
                    plain_start = j;
                }
                '$' => {
                    if plain_start < j {
                        parts.push(Token {
                            range: plain_start..j,
                            kind: Kind::Arg,
                        });
                    }
                    let ve = var_end(text, j);
                    parts.push(Token {
                        range: j..ve,
                        kind: Kind::Variable,
                    });
                    unquoted.push_str(&text[j..ve]);
                    j = ve.max(j + 1);
                    plain_start = j;
                }
                _ => {
                    unquoted.push(ch);
                    j += ch.len_utf8();
                }
            }
        }
        if plain_start < j {
            parts.push(Token {
                range: plain_start..j,
                kind: Kind::Arg,
            });
        }
        if open_quote {
            out.incomplete = true;
        }
        let word = &text[start..j];

        // What kind is the word as a whole?
        let is_assignment = expect_cmd
            && word.split_once('=').is_some_and(|(k, _)| {
                !k.is_empty() && k.chars().all(|c| c.is_alphanumeric() || c == '_')
            });
        let whole = if after_redirect {
            after_redirect = false;
            Kind::Arg
        } else if is_assignment {
            Kind::Assignment
        } else if expect_cmd {
            if KEYWORDS.contains(&word) {
                Kind::Keyword
            } else if commands.knows(&unquoted, cwd) == Some(false) && !open_quote {
                Kind::UnknownCommand
            } else {
                Kind::Command
            }
        } else if word.starts_with('-') && word.len() > 1 {
            Kind::Flag
        } else {
            Kind::Arg
        };

        match word {
            "if" | "for" | "while" | "until" | "case" | "{" if expect_cmd => depth += 1,
            "fi" | "done" | "esac" | "}" if expect_cmd => depth -= 1,
            _ => {}
        }

        for p in parts {
            let kind = match p.kind {
                Kind::Arg => whole,
                k => k,
            };
            out.tokens.push(Token {
                range: p.range,
                kind,
            });
        }
        if whole != Kind::Assignment && whole != Kind::Keyword {
            out.words.push(Word {
                range: start..j,
                text: unquoted,
                index: word_index,
                command_start,
            });
            word_index += 1;
        } else if whole == Kind::Keyword && !COMMAND_PREFIXES.contains(&word) {
            // `for x in`, `case $x in`: the following words are arguments.
            out.words.push(Word {
                range: start..j,
                text: unquoted,
                index: word_index,
                command_start,
            });
            word_index += 1;
        }
        expect_cmd = match whole {
            Kind::Assignment => true,
            Kind::Keyword | Kind::Command | Kind::UnknownCommand => {
                COMMAND_PREFIXES.contains(&word)
                    || (whole == Kind::Keyword
                        && word != "in"
                        && !matches!(word, "for" | "case" | "select" | "function"))
            }
            _ => false,
        };
        if expect_cmd {
            word_index = 0;
            command_start = out.words.len();
        }
        last_significant = Some("word");
        i = j;
    }

    if depth > 0 || matches!(last_significant, Some("&&")) || text.ends_with('|') {
        out.incomplete = true;
    }
    out
}

/// End of `$name`, `${...}`, `$(...)`, `$1`, `$?` starting at `i` (a `$`).
fn var_end(text: &str, i: usize) -> usize {
    let b = text.as_bytes();
    let mut j = i + 1;
    match b.get(j) {
        Some(b'{') | Some(b'(') => {
            let (open, close) = if b[j] == b'{' {
                (b'{', b'}')
            } else {
                (b'(', b')')
            };
            let mut depth = 0;
            while j < b.len() {
                if b[j] == open {
                    depth += 1;
                } else if b[j] == close {
                    depth -= 1;
                    if depth == 0 {
                        return j + 1;
                    }
                }
                j += 1;
            }
            b.len()
        }
        Some(c) if b"?!$#@*-0123456789".contains(c) => j + 1,
        _ => {
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            j
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_paths_are_never_checked_here() {
        let local = CommandSet::new(["ls".into()]);
        let remote = CommandSet::remote(["ls".into()]);
        let cwd = Path::new("/");
        assert_eq!(local.knows("/no/such/tool", cwd), Some(false));
        assert_eq!(remote.knows("/no/such/tool", cwd), None);
        assert_eq!(remote.knows("ls", cwd), Some(true));
        assert_eq!(remote.knows("nope", cwd), Some(false));
    }

    fn kinds(text: &str) -> Vec<(String, Kind)> {
        let cmds = CommandSet::new(["git".into(), "ls".into(), "grep".into()]);
        lex(text, &cmds, Path::new("/"))
            .tokens
            .into_iter()
            .map(|t| (text[t.range].to_owned(), t.kind))
            .collect()
    }

    #[test]
    fn commands_flags_strings_and_operators() {
        use Kind::*;
        assert_eq!(
            kinds("git commit -m \"hola $USER\" && ls | grep x > out.txt"),
            vec![
                ("git".into(), Command),
                ("commit".into(), Arg),
                ("-m".into(), Flag),
                ("\"hola ".into(), String),
                ("$USER".into(), Variable),
                ("\"".into(), String),
                ("&&".into(), Operator),
                ("ls".into(), Command),
                ("|".into(), Operator),
                ("grep".into(), Command),
                ("x".into(), Arg),
                (">".into(), Redirect),
                ("out.txt".into(), Arg),
            ]
        );
    }

    #[test]
    fn unknown_commands_and_unclosed_quotes() {
        use Kind::*;
        assert_eq!(kinds("gti status")[0], ("gti".into(), UnknownCommand));
        assert_eq!(kinds("cd /tmp")[0], ("cd".into(), Command));
        assert_eq!(kinds("FOO=1 ls")[0], ("FOO=1".into(), Assignment));
        assert_eq!(kinds("FOO=1 ls")[1], ("ls".into(), Command));
        let k = kinds("echo 'abc");
        assert_eq!(k.last().unwrap().1, Error);
        assert_eq!(kinds("sudo nope")[1], ("nope".into(), UnknownCommand));
        // Nothing is "unknown" before the shell told us its commands.
        let l = lex("whatever", &CommandSet::default(), Path::new("/"));
        assert_eq!(l.tokens[0].kind, Command);
    }

    #[test]
    fn incomplete_input_waits_for_more() {
        let c = CommandSet::default();
        let p = Path::new("/");
        assert!(lex("echo \"abc", &c, p).incomplete);
        assert!(lex("ls &&", &c, p).incomplete);
        assert!(lex("ls |", &c, p).incomplete);
        assert!(lex("for f in *; do", &c, p).incomplete);
        assert!(lex("echo a \\", &c, p).incomplete);
        assert!(!lex("for f in *; do echo $f; done", &c, p).incomplete);
        assert!(!lex("echo 'a b' # comment \"", &c, p).incomplete);
        assert!(!lex("ls & ", &c, p).incomplete);
    }

    #[test]
    fn words_know_their_position() {
        let l = lex(
            "git checkout ma && cd sr",
            &CommandSet::default(),
            Path::new("/"),
        );
        let w: Vec<(&str, usize)> = l.words.iter().map(|w| (w.text.as_str(), w.index)).collect();
        assert_eq!(
            w,
            vec![("git", 0), ("checkout", 1), ("ma", 2), ("cd", 0), ("sr", 1)]
        );
        let l = lex("echo 'a b'c", &CommandSet::default(), Path::new("/"));
        assert_eq!(l.words[1].text, "a bc");
    }
}
