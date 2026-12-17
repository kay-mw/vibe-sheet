//! Remembers which sheets were open, so starting with no files (e.g. from a
//! launcher) picks up where you left off.
//!
//! Kept in `$XDG_STATE_HOME/vibe-sheet/session.toml`
//! (`~/.local/state/vibe-sheet/session.toml` by default).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
pub struct Session {
    /// The folder that was opened, if any (reopening it picks up new CSVs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// The active tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<PathBuf>,
    /// Every tab that has a file, in tab order. Untitled tabs aren't kept.
    #[serde(default)]
    pub tabs: Vec<PathBuf>,
}

impl Session {
    pub fn is_empty(&self) -> bool {
        self.folder.is_none() && self.tabs.is_empty()
    }

    pub fn load(file: &Path) -> Option<Self> {
        toml::from_str(&std::fs::read_to_string(file).ok()?).ok()
    }

    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string(self).map_err(std::io::Error::other)?;
        // Write then rename, so a crash never leaves half a file.
        let tmp = file.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, file)
    }
}

/// Where the session lives, or `None` with no home directory.
pub fn default_file() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(state.join("vibe-sheet").join("session.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_a_file() {
        let dir = std::env::temp_dir().join(format!("vibe-sheet-session-{}", std::process::id()));
        let file = dir.join("nested/session.toml");
        let s = Session {
            folder: Some("/music".into()),
            active: Some("/music/songs.csv".into()),
            tabs: vec!["/music/albums.csv".into(), "/music/songs.csv".into()],
        };
        s.save(&file).unwrap();
        assert_eq!(Session::load(&file), Some(s));

        let bare = Session {
            tabs: vec!["/x.csv".into()],
            ..Default::default()
        };
        bare.save(&file).unwrap();
        assert_eq!(Session::load(&file), Some(bare));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
