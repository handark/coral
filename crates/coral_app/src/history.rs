//! Command history: finished commands go to SQLite on a background thread,
//! so the UI never waits on the disk. Reads (Ctrl+R, suggestions) use their
//! own connection; SQLite in WAL mode lets both run at once.

use coral_i18n::t;
use std::cell::RefCell;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};

use coral_editor::suggest::Past;
use coral_history::{Entry, History};

static WRITER: OnceLock<Option<Sender<Entry>>> = OnceLock::new();
/// Newest-first recent runs for suggestions; `None` until loaded.
static RECENT: Mutex<Option<Arc<Vec<Past>>>> = Mutex::new(None);
const RECENT_LIMIT: usize = 5000;

thread_local! {
    static READER: RefCell<Option<History>> = const { RefCell::new(None) };
}

fn writer() -> Option<&'static Sender<Entry>> {
    WRITER
        .get_or_init(|| {
            let (tx, rx) = channel::<Entry>();
            std::thread::Builder::new()
                .name("history".into())
                .spawn(move || {
                    let mut db = match History::open(&coral_history::default_path()) {
                        Ok(db) => db,
                        Err(e) => {
                            eprintln!("{}", t!("log.history", error = e));
                            return;
                        }
                    };
                    import_zsh_history(&mut db);
                    for e in rx {
                        if let Err(err) = db.add(&e) {
                            eprintln!("{}", t!("log.history_save", error = err));
                        }
                    }
                })
                .ok()?;
            Some(tx)
        })
        .as_ref()
}

/// Brings in `~/.zsh_history` the first time, so Ctrl+R and suggestions
/// know your past commands from day one.
fn import_zsh_history(db: &mut History) {
    let path = std::env::var_os("HISTFILE")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".zsh_history")));
    let Some(bytes) = path.and_then(|p| std::fs::read(p).ok()) else {
        return;
    };
    let entries: Vec<Entry> = coral_editor::zsh_history::parse(&bytes)
        .into_iter()
        .map(|e| Entry {
            command: e.command,
            cwd: None,
            exit: None,
            duration_ms: e.duration_s.map(|s| s * 1000),
            started_at: e.started_at.unwrap_or(0),
        })
        .collect();
    match db.import_once("zsh_history", &entries) {
        Ok(0) => {}
        Ok(_) => *RECENT.lock().unwrap_or_else(|e| e.into_inner()) = None,
        Err(e) => eprintln!("{}", t!("log.history_import", error = e)),
    }
}

/// Starts the writer (and the one-time import) early, at launch.
pub fn init() {
    let _ = writer();
}

pub fn record(e: Entry) {
    if let Ok(mut recent) = RECENT.lock()
        && let Some(list) = recent.as_mut()
    {
        let mut v = Vec::with_capacity(list.len() + 1);
        v.push(Past {
            command: e.command.clone(),
            cwd: e.cwd.clone(),
            exit: e.exit,
        });
        v.extend(list.iter().take(RECENT_LIMIT - 1).cloned());
        *list = Arc::new(v);
    }
    if let Some(tx) = writer() {
        let _ = tx.send(e);
    }
}

fn with_reader<T>(f: impl FnOnce(&History) -> rusqlite_result::Result<T>) -> Option<T> {
    READER.with(|r| {
        let mut r = r.borrow_mut();
        if r.is_none() {
            *r = History::open(&coral_history::default_path()).ok();
        }
        r.as_ref().and_then(|db| f(db).ok())
    })
}

mod rusqlite_result {
    pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
}

/// Newest-first runs for autosuggestions.
pub fn recent() -> Arc<Vec<Past>> {
    let mut guard = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(list) = guard.as_ref() {
        return list.clone();
    }
    let list: Vec<Past> = with_reader(|db| Ok(db.recent(RECENT_LIMIT)?))
        .unwrap_or_default()
        .into_iter()
        .map(|e| Past {
            command: e.command,
            cwd: e.cwd,
            exit: e.exit,
        })
        .collect();
    let list = Arc::new(list);
    *guard = Some(list.clone());
    list
}

/// One row per command, newest first; only those run in `cwd` if given.
pub fn unique(cwd: Option<&str>) -> Vec<Entry> {
    with_reader(|db| Ok(db.recent_unique(cwd, 20_000)?)).unwrap_or_default()
}
