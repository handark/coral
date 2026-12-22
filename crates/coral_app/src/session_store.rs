//! Saving and restoring windows, tabs, splits and folders between launches.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::pane_tree::{Node, PaneId};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub tree: Node,
    pub focused: PaneId,
    /// Working directory of each pane, in `tree.panes()` order.
    pub cwds: Vec<Option<PathBuf>>,
    /// The name the user gave the tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    pub sidebar: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedSession {
    pub version: u32,
    pub windows: Vec<SavedWindow>,
}

const VERSION: u32 = 1;

/// `~/Library/Application Support/Coral/session.json` on macOS.
/// `CORAL_SESSION_FILE` overrides it (used by tests and demos).
pub fn default_path() -> PathBuf {
    if let Some(p) = std::env::var_os("CORAL_SESSION_FILE") {
        return PathBuf::from(p);
    }
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Coral")
        .join("session.json")
}

/// Reads a saved session. Anything unreadable or from another version is
/// ignored rather than blocking startup.
pub fn load(path: &Path) -> Option<SavedSession> {
    let text = std::fs::read_to_string(path).ok()?;
    let s: SavedSession = serde_json::from_str(&text).ok()?;
    (s.version == VERSION && !s.windows.is_empty()).then_some(s)
}

/// Writes atomically (temp file then rename) so a crash never leaves half a file.
pub fn save(path: &Path, windows: Vec<SavedWindow>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let s = SavedSession {
        version: VERSION,
        windows,
    };
    let tmp = path.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(&s).map_err(std::io::Error::other)?,
    )?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane_tree::Axis;

    #[test]
    fn round_trip_and_bad_files() {
        let dir = std::env::temp_dir().join(format!("coral-session-{}", std::process::id()));
        let path = dir.join("session.json");
        let mut tree = Node::Leaf(1);
        tree.split(1, Axis::Horizontal, 2);
        let w = SavedWindow {
            tabs: vec![SavedTab {
                tree,
                focused: 2,
                cwds: vec![Some("/tmp".into()), None],
                name: Some("servidor".into()),
            }],
            active: 0,
            sidebar: true,
            sidebar_width: Some(260.0),
        };
        save(&path, vec![w.clone()]).unwrap();
        assert_eq!(load(&path).unwrap().windows, vec![w]);

        // Files from before tabs had names still open.
        std::fs::write(
            &path,
            r#"{"version":1,"windows":[{"tabs":[{"tree":{"Leaf":1},"focused":1,"cwds":[null]}],"active":0,"sidebar":true}]}"#,
        )
        .unwrap();
        let old = load(&path).unwrap();
        assert_eq!(old.windows[0].tabs[0].name, None);
        assert_eq!(old.windows[0].sidebar_width, None);

        std::fs::write(&path, "{nope").unwrap();
        assert_eq!(load(&path), None);
        save(&path, vec![]).unwrap();
        assert_eq!(load(&path), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
