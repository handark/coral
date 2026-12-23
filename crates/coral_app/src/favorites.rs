//! Favorite commands: long ones worth keeping under a name of your own.
//! They live in `favorites.json`, next to the history, and every window
//! shares them.

use coral_i18n::t;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Favorite {
    pub id: u64,
    pub name: String,
    pub command: String,
    /// Where it runs; `None` is wherever you are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub new_tab: bool,
}

/// What the form starts with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    /// The favorite being changed; `None` makes a new one.
    pub id: Option<u64>,
    pub name: String,
    pub command: String,
    /// The folder it can be tied to.
    pub folder: Option<String>,
    /// Whether it is tied to it.
    pub in_folder: bool,
    pub new_tab: bool,
}

impl Draft {
    /// To save `command`, or to change it when it is a favorite already.
    /// `ran_in` is where it ran, if known, and `here` the pane's folder.
    pub fn of(command: &str, ran_in: Option<String>, here: Option<String>, stays: bool) -> Self {
        match find(command, ran_in.as_deref()) {
            Some(f) => Self::change(&f, ran_in.or(here)),
            None => Self {
                id: None,
                name: suggest_name(command),
                command: command.trim().to_owned(),
                in_folder: ran_in.is_some(),
                folder: ran_in.or(here),
                new_tab: stays,
            },
        }
    }

    pub fn change(f: &Favorite, here: Option<String>) -> Self {
        Self {
            id: Some(f.id),
            name: f.name.clone(),
            command: f.command.clone(),
            in_folder: f.cwd.is_some(),
            folder: f.cwd.clone().or(here),
            new_tab: f.new_tab,
        }
    }
}

/// A short command names itself; a long one goes by its program.
pub fn suggest_name(command: &str) -> String {
    let line = command.trim().lines().next().unwrap_or("").trim();
    if line.chars().count() <= 28 {
        return line.to_owned();
    }
    let program = line
        .split_whitespace()
        .find(|w| *w != "sudo" && !w.contains('='))
        .unwrap_or(line);
    let name = program.rsplit('/').next().unwrap_or(program);
    name.chars().take(28).collect()
}

/// `None` until read from disk.
static ALL: Mutex<Option<Arc<Vec<Favorite>>>> = Mutex::new(None);

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    favorites: Vec<Favorite>,
}

/// `~/Library/Application Support/Coral/favorites.json` on macOS.
/// `CORAL_FAVORITES_FILE` overrides it (used by tests and demos).
fn default_path() -> PathBuf {
    if let Some(p) = std::env::var_os("CORAL_FAVORITES_FILE") {
        return PathBuf::from(p);
    }
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Coral")
        .join("favorites.json")
}

fn read(path: &Path) -> std::io::Result<Vec<Favorite>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let file: File = serde_json::from_str(&text).map_err(std::io::Error::other)?;
    Ok(file.favorites)
}

/// Writes atomically, like the session.
fn write(path: &Path, favorites: &[Favorite]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = File {
        version: 1,
        favorites: favorites.to_vec(),
    };
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

/// Every favorite, in the order they were saved.
pub fn all() -> Arc<Vec<Favorite>> {
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    all.get_or_insert_with(|| {
        Arc::new(read(&default_path()).unwrap_or_else(|e| {
            eprintln!("{}", t!("log.favorites", error = e));
            Vec::new()
        }))
    })
    .clone()
}

/// Reads the file again first: another Coral may have changed it. One that
/// cannot be read is an error, so nothing in it is lost.
fn change(edit: impl FnOnce(&mut Vec<Favorite>)) -> std::io::Result<()> {
    let path = default_path();
    let mut list = read(&path)?;
    edit(&mut list);
    write(&path, &list)?;
    *ALL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(list));
    Ok(())
}

fn put(list: &mut Vec<Favorite>, mut f: Favorite) {
    match list.iter_mut().find(|o| o.id == f.id) {
        Some(old) => *old = f,
        None => {
            f.id = list.iter().map(|o| o.id).max().unwrap_or(0) + 1;
            list.push(f);
        }
    }
}

/// Saves a new favorite (id 0) or the changes to one.
pub fn save(f: Favorite) -> std::io::Result<()> {
    change(|list| put(list, f))
}

pub fn remove(id: u64) -> std::io::Result<()> {
    change(|list| list.retain(|f| f.id != id))
}

/// The favorite that runs `command` in `cwd` (anywhere, if not known).
pub fn find(command: &str, cwd: Option<&str>) -> Option<Favorite> {
    find_in(&all(), command, cwd).cloned()
}

fn find_in<'a>(list: &'a [Favorite], command: &str, cwd: Option<&str>) -> Option<&'a Favorite> {
    let command = command.trim();
    let mut same = list.iter().filter(|f| f.command == command);
    match cwd {
        None => same.next(),
        Some(_) => same
            .clone()
            .find(|f| f.cwd.as_deref() == cwd)
            .or_else(|| same.find(|f| f.cwd.is_none())),
    }
}

/// One favorite found, and the characters that matched.
#[derive(Debug, PartialEq, Eq)]
pub struct Hit {
    pub index: usize,
    pub name: Vec<usize>,
    pub command: Vec<usize>,
}

/// Every word of `query` must be in the name or anywhere in the command.
/// Those found by name go first.
pub fn search(list: &[Favorite], query: &str) -> Vec<Hit> {
    let words: Vec<Vec<char>> = query.split_whitespace().map(folded).collect();
    let mut hits: Vec<(usize, Hit)> = list
        .iter()
        .enumerate()
        .filter_map(|(index, f)| {
            let (name, command) = (folded(&f.name), folded(&f.command));
            let mut hit = Hit {
                index,
                name: Vec::new(),
                command: Vec::new(),
            };
            let mut by_name = 0;
            for w in &words {
                let in_name = position(&name, w);
                let in_command = position(&command, w);
                if in_name.is_none() && in_command.is_none() {
                    return None;
                }
                by_name += usize::from(in_name.is_some());
                hit.name
                    .extend(in_name.into_iter().flat_map(|i| i..i + w.len()));
                hit.command
                    .extend(in_command.into_iter().flat_map(|i| i..i + w.len()));
            }
            Some((by_name, hit))
        })
        .collect();
    // Stable: equals stay in the order they were saved.
    hits.sort_by_key(|(by_name, _)| std::cmp::Reverse(*by_name));
    hits.into_iter().map(|(_, h)| h).collect()
}

/// Lowercase and without accents, one character for each.
fn folded(s: &str) -> Vec<char> {
    s.chars().map(coral_editor::fuzzy::fold).collect()
}

fn position(hay: &[char], needle: &[char]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The part of a long command to show in `width` characters so that its
/// first match is in view, and the matches in it.
pub fn excerpt(command: &str, matched: &[usize], width: usize) -> (String, Vec<usize>) {
    let line = command.lines().next().unwrap_or("");
    let total = line.chars().count();
    let first = matched.iter().min().copied().unwrap_or(0);
    let last = matched.iter().max().copied().unwrap_or(0);
    // Matches past the first line have nothing to point at.
    if total <= width || last < width.saturating_sub(1) || first >= total {
        return (line.to_owned(), matched.to_vec());
    }
    let from = first.saturating_sub(width / 3).min(total - width + 1);
    let mut text = String::from("…");
    text.extend(line.chars().skip(from));
    let matched = matched
        .iter()
        .filter(|i| **i >= from)
        .map(|i| i - from + 1)
        .collect();
    (text, matched)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROXY: &str = "cloud-sql-proxy \"proj:us-central1:main-mysql?port=3306\" \"proj:us-central1:inventory?port=3307\"";

    fn f(id: u64, name: &str, command: &str, cwd: Option<&str>) -> Favorite {
        Favorite {
            id,
            name: name.into(),
            command: command.into(),
            cwd: cwd.map(Into::into),
            new_tab: false,
        }
    }

    #[test]
    fn finds_by_name_or_any_part_of_the_command() {
        let list = [
            f(1, "Servidor", "npm run dev", None),
            f(2, "Proxy de producción", PROXY, Some("/Users/ana")),
            f(3, "Inventory", "php -S localhost:8000", None),
        ];
        let ids =
            |q: &str| -> Vec<u64> { search(&list, q).iter().map(|h| list[h.index].id).collect() };
        assert_eq!(ids(""), [1, 2, 3]);
        assert_eq!(ids("PRODUCCION"), [2]);
        assert_eq!(ids("3307"), [2]);
        // By name first, even if saved later.
        assert_eq!(ids("inventory"), [3, 2]);
        assert_eq!(ids("mysql proxy"), [2]);
        assert!(ids("proxy nada").is_empty());
        assert_eq!(search(&list, "run")[0].command, [4, 5, 6]);
    }

    #[test]
    fn a_match_far_away_is_brought_into_view() {
        let list = [f(1, "x", PROXY, None)];
        let hit = &search(&list, "inventory")[0];
        let (text, at) = excerpt(PROXY, &hit.command, 60);
        let chars: Vec<char> = text.chars().collect();
        assert_eq!(chars[0], '…');
        assert_eq!(
            at.iter().map(|i| chars[*i]).collect::<String>(),
            "inventory"
        );
        assert!(at.iter().all(|i| *i < 60));
        assert_eq!(excerpt(PROXY, &[0, 1], 60), (PROXY.into(), vec![0, 1]));
        assert_eq!(excerpt("ls\npwd", &[4], 60).0, "ls");
    }

    #[test]
    fn the_same_command_in_two_folders_is_two_favorites() {
        let list = [
            f(1, "Web", "npm run dev", Some("/web")),
            f(2, "Api", "npm run dev", Some("/api")),
            f(3, "Estado", "git status", None),
        ];
        let id = |c: &str, d: Option<&str>| find_in(&list, c, d).map(|f| f.id);
        assert_eq!(id("npm run dev ", Some("/api")), Some(2));
        assert_eq!(id("npm run dev", Some("/otra")), None);
        assert_eq!(id("npm run dev", None), Some(1));
        assert_eq!(id("git status", Some("/web")), Some(3));
    }

    #[test]
    fn names_itself() {
        assert_eq!(suggest_name("npm run dev"), "npm run dev");
        assert_eq!(suggest_name(PROXY), "cloud-sql-proxy");
        assert_eq!(
            suggest_name("PORT=1 sudo /usr/local/bin/servidor --con --muchas --opciones"),
            "servidor"
        );
    }

    #[test]
    fn saves_changes_and_never_overwrites_what_it_cannot_read() {
        let dir = std::env::temp_dir().join(format!("coral-fav-{}", std::process::id()));
        let path = dir.join("favorites.json");
        assert_eq!(read(&path).unwrap(), []);
        let mut list = Vec::new();
        put(&mut list, f(0, "a", "ls", None));
        put(&mut list, f(0, "b", "pwd", Some("/tmp")));
        put(&mut list, f(1, "c", "ls -l", None));
        assert_eq!(list.iter().map(|f| f.id).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(list[0].name, "c");
        write(&path, &list).unwrap();
        assert_eq!(read(&path).unwrap(), list);
        std::fs::write(&path, "{nope").unwrap();
        assert!(read(&path).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
