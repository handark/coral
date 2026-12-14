//! Command history in SQLite: every command that finished, with its folder,
//! exit code, duration and start time. Ctrl+R (Phase 4) reads it.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};

/// One finished command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub command: String,
    pub cwd: Option<String>,
    pub exit: Option<i32>,
    pub duration_ms: Option<u64>,
    /// Unix seconds.
    pub started_at: u64,
}

pub struct History {
    db: Connection,
}

/// `~/Library/Application Support/Coral/history.sqlite3` on macOS.
pub fn default_path() -> PathBuf {
    if let Some(p) = std::env::var_os("CORAL_HISTORY_FILE") {
        return PathBuf::from(p);
    }
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Coral")
        .join("history.sqlite3")
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS commands (
    id          INTEGER PRIMARY KEY,
    command     TEXT    NOT NULL,
    cwd         TEXT,
    exit_code   INTEGER,
    duration_ms INTEGER,
    started_at  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS commands_started ON commands(started_at);
CREATE INDEX IF NOT EXISTS commands_cwd ON commands(cwd);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
";

impl History {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let db = Connection::open(path)?;
        // WAL lets several windows write without blocking each other.
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        db.execute_batch(SCHEMA)?;
        Ok(Self { db })
    }

    pub fn in_memory() -> rusqlite::Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(SCHEMA)?;
        Ok(Self { db })
    }

    pub fn add(&self, e: &Entry) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT INTO commands (command, cwd, exit_code, duration_ms, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                e.command,
                e.cwd,
                e.exit,
                e.duration_ms.map(|d| d as i64),
                e.started_at as i64
            ],
        )?;
        Ok(())
    }

    /// Newest first; `query` matches anywhere in the command, case-insensitive.
    /// Repeated commands appear once, at their latest run.
    pub fn search(&self, query: &str, limit: usize) -> rusqlite::Result<Vec<Entry>> {
        let pattern = format!(
            "%{}%",
            query
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let mut stmt = self.db.prepare(
            "SELECT command, cwd, exit_code, duration_ms, started_at FROM commands
             WHERE id IN (
                 SELECT MAX(id) FROM commands
                 WHERE command LIKE ?1 ESCAPE '\\'
                 GROUP BY command
             )
             ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![pattern, limit as i64], row_to_entry)?;
        rows.collect()
    }

    /// Newest first, one row per command (its latest run), optionally only
    /// those run in `cwd`. Ctrl+R ranks these with fuzzy matching.
    pub fn recent_unique(&self, cwd: Option<&str>, limit: usize) -> rusqlite::Result<Vec<Entry>> {
        let mut stmt = self.db.prepare(
            "SELECT command, cwd, exit_code, duration_ms, MAX(started_at) AS at FROM commands
             WHERE ?1 IS NULL OR cwd = ?1
             GROUP BY command
             ORDER BY at DESC, MAX(id) DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![cwd, limit as i64], row_to_entry)?;
        rows.collect()
    }

    /// The latest runs, newest first, repeats included (for suggestions).
    pub fn recent(&self, limit: usize) -> rusqlite::Result<Vec<Entry>> {
        let mut stmt = self.db.prepare(
            "SELECT command, cwd, exit_code, duration_ms, started_at FROM commands
             ORDER BY started_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], row_to_entry)?;
        rows.collect()
    }

    /// Adds old commands (e.g. from ~/.zsh_history) once: `key` marks that
    /// it was done. Returns how many were added.
    pub fn import_once(&mut self, key: &str, entries: &[Entry]) -> rusqlite::Result<usize> {
        let done: Option<String> = self
            .db
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .ok();
        if done.is_some() {
            return Ok(0);
        }
        let tx = self.db.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO commands (command, cwd, exit_code, duration_ms, started_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for e in entries {
                stmt.execute(params![
                    e.command,
                    e.cwd,
                    e.exit,
                    e.duration_ms.map(|d| d as i64),
                    e.started_at as i64
                ])?;
            }
            tx.execute(
                "INSERT INTO meta (key, value) VALUES (?1, ?2)",
                params![key, entries.len().to_string()],
            )?;
        }
        tx.commit()?;
        Ok(entries.len())
    }

    pub fn count(&self) -> rusqlite::Result<u64> {
        self.db
            .query_row("SELECT COUNT(*) FROM commands", [], |r| r.get::<_, i64>(0))
            .map(|n| n as u64)
    }
}

fn row_to_entry(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        command: r.get(0)?,
        cwd: r.get(1)?,
        exit: r.get(2)?,
        duration_ms: r.get::<_, Option<i64>>(3)?.map(|d| d as u64),
        started_at: r.get::<_, Option<i64>>(4)?.unwrap_or(0) as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(cmd: &str, exit: i32, at: u64) -> Entry {
        Entry {
            command: cmd.into(),
            cwd: Some("/tmp".into()),
            exit: Some(exit),
            duration_ms: Some(12),
            started_at: at,
        }
    }

    #[test]
    fn stores_and_finds_newest_first_without_repeats() {
        let h = History::in_memory().unwrap();
        h.add(&entry("npm run dev", 0, 1)).unwrap();
        h.add(&entry("git status", 0, 2)).unwrap();
        h.add(&entry("npm run dev", 130, 3)).unwrap();
        assert_eq!(h.count().unwrap(), 3);
        let all = h.search("", 10).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].command, "npm run dev");
        assert_eq!(all[0].exit, Some(130));
        let found = h.search("STATUS", 10).unwrap();
        assert_eq!(found[0].command, "git status");
    }

    #[test]
    fn like_wildcards_are_literal() {
        let h = History::in_memory().unwrap();
        h.add(&entry("echo 100%", 0, 1)).unwrap();
        h.add(&entry("echo 1000", 0, 2)).unwrap();
        let found = h.search("0%", 10).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].command, "echo 100%");
    }

    #[test]
    fn recent_by_folder_and_import_once() {
        let mut h = History::in_memory().unwrap();
        let mut old = entry("ls", 0, 1);
        old.cwd = None;
        assert_eq!(
            h.import_once("zsh", &[old.clone(), entry("vim", 0, 2)])
                .unwrap(),
            2
        );
        assert_eq!(h.import_once("zsh", &[old]).unwrap(), 0);
        h.add(&entry("cargo test", 101, 10)).unwrap();
        let mut b = entry("cargo test", 0, 20);
        b.cwd = Some("/app".into());
        h.add(&b).unwrap();
        let all = h.recent_unique(None, 10).unwrap();
        assert_eq!(
            all.iter().map(|e| e.command.as_str()).collect::<Vec<_>>(),
            vec!["cargo test", "vim", "ls"]
        );
        assert_eq!(all[0].exit, Some(0));
        let here = h.recent_unique(Some("/app"), 10).unwrap();
        assert_eq!(here.len(), 1);
        assert_eq!(h.recent(10).unwrap().len(), 4);
    }

    #[test]
    fn persists_on_disk() {
        let dir = std::env::temp_dir().join(format!("coral-hist-{}", std::process::id()));
        let path = dir.join("h.sqlite3");
        History::open(&path)
            .unwrap()
            .add(&entry("ls", 0, 5))
            .unwrap();
        assert_eq!(History::open(&path).unwrap().count().unwrap(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }
}
