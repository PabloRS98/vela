//! Open portable JSON session persistence with `.bak` backup and lazy tab restore.

use std::fs;
use std::path::{Path, PathBuf};

use engine_api::{TabId, TabLifecycleState, WorkspaceId};
use serde::{Deserialize, Serialize};

use crate::tabs::{BrowserState, TabRecord, Workspace};
use crate::url_input::SearchEngine;

const SESSION_VERSION: u32 = 1;

fn default_auto_check_updates() -> bool {
    true
}

/// On-disk portable representation of Vela's workspaces, tabs, and preferences.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedSession {
    pub version: u32,
    pub workspaces: Vec<Workspace>,
    pub active_workspace_id: WorkspaceId,
    pub tabs: Vec<TabRecord>,
    pub active_tab_id: Option<TabId>,
    #[serde(default)]
    pub search_engine: SearchEngine,
    #[serde(default = "default_auto_check_updates")]
    pub auto_check_updates: bool,
}

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".bak");
    PathBuf::from(name)
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}

/// Atomically persists the session as readable JSON, filtering out ephemeral tabs
/// and keeping a `.bak` copy of the previous file.
pub fn save_session_atomic(
    path: &Path,
    state: &BrowserState,
    search_engine: &SearchEngine,
    auto_check_updates: bool,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let tabs: Vec<TabRecord> = state
        .tabs
        .iter()
        .filter(|t| !t.is_ephemeral)
        .cloned()
        .collect();
    let active_tab_id = state
        .active_tab_id
        .filter(|id| tabs.iter().any(|t| t.id == *id))
        .or_else(|| tabs.first().map(|t| t.id));

    let payload = PersistedSession {
        version: SESSION_VERSION,
        workspaces: state.workspaces.clone(),
        active_workspace_id: state.active_workspace_id,
        tabs,
        active_tab_id,
        search_engine: search_engine.clone(),
        auto_check_updates,
    };

    let json = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
    let tmp = temp_path(path);
    fs::write(&tmp, json).map_err(|e| e.to_string())?;

    if path.exists() {
        let bak = backup_path(path);
        let _ = fs::copy(path, bak);
    }

    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

/// Loads the persisted session (falling back to `.bak` if needed) with **Lazy Tab Restore**:
/// every tab except `active_tab_id` starts in `TabLifecycleState::Discarded`.
pub fn load_session(path: &Path) -> Option<(BrowserState, SearchEngine, bool)> {
    let bak = backup_path(path);
    let session = read_session_file(path).or_else(|| read_session_file(&bak))?;

    let mut tabs = session.tabs;
    for tab in &mut tabs {
        if Some(tab.id) == session.active_tab_id {
            tab.state = TabLifecycleState::Active;
        } else {
            tab.state = TabLifecycleState::Discarded;
        }
    }

    let state = BrowserState::from_parts(
        session.workspaces,
        session.active_workspace_id,
        tabs,
        session.active_tab_id,
    );
    Some((state, session.search_engine, session.auto_check_updates))
}

fn read_session_file(path: &Path) -> Option<PersistedSession> {
    let bytes = fs::read_to_string(path).ok()?;
    serde_json::from_str(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;

    #[test]
    fn roundtrip_filters_ephemeral_and_lazy_restores() {
        let dir = std::env::temp_dir().join(format!("vela_test_{}", uuid::Uuid::new_v4()));
        let path = dir.join("session.json");

        let mut state = BrowserState::new();
        let t1 = state.new_tab(Url::parse("https://example.com").unwrap(), "Example");
        let t2 = state.new_tab(Url::parse("https://rust-lang.org").unwrap(), "Rust");
        let _eph = state.new_ephemeral_tab(Url::parse("https://secret.test").unwrap(), "Temp", 10);
        state.select_tab(t2);

        save_session_atomic(&path, &state, &SearchEngine::BraveSearch, false).unwrap();
        // Second save should create `.bak`.
        save_session_atomic(&path, &state, &SearchEngine::BraveSearch, false).unwrap();
        assert!(backup_path(&path).exists());

        let (restored, engine, auto_check) = load_session(&path).unwrap();
        assert_eq!(engine, SearchEngine::BraveSearch);
        assert!(!auto_check);
        assert_eq!(restored.tabs.len(), 2);
        assert_eq!(
            restored.tab(t1).unwrap().state,
            TabLifecycleState::Discarded
        );
        assert_eq!(restored.tab(t2).unwrap().state, TabLifecycleState::Active);

        let _ = fs::remove_dir_all(&dir);
    }
}
