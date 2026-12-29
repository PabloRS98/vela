//! Tab, workspace, and browser state management (`Send + Sync`).

use engine_api::{EngineEvent, ProfileId, TabId, TabLifecycleState, WorkspaceId};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

/// Logical workspace bound to an isolated container profile.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    pub profile_id: ProfileId,
}

impl Workspace {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: WorkspaceId(Uuid::new_v4()),
            name: name.into(),
            profile_id: ProfileId::new(),
        }
    }
}

/// Metadata for a single tab managed by `browser-core`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TabRecord {
    pub id: TabId,
    pub workspace_id: WorkspaceId,
    pub profile_id: ProfileId,
    pub url: Url,
    pub title: String,
    pub state: TabLifecycleState,
    pub pinned: bool,
    #[serde(default)]
    pub is_essential: bool,
    #[serde(default)]
    pub is_ephemeral: bool,
    #[serde(skip)]
    pub is_playing_audio: bool,
    #[serde(default)]
    pub last_active_epoch_secs: u64,
    pub origin_url: Url,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub loading: bool,
}

/// Platform-agnostic root state for a Vela browser window.
#[derive(Debug)]
pub struct BrowserState {
    next_tab_id: u64,
    pub workspaces: Vec<Workspace>,
    pub active_workspace_id: WorkspaceId,
    pub tabs: Vec<TabRecord>,
    pub active_tab_id: Option<TabId>,
}

impl BrowserState {
    pub fn new() -> Self {
        let default_workspace = Workspace::new("Personal");
        let active_workspace_id = default_workspace.id;
        Self {
            next_tab_id: 1,
            workspaces: vec![default_workspace],
            active_workspace_id,
            tabs: Vec::new(),
            active_tab_id: None,
        }
    }

    /// Reconstructs `BrowserState` from persisted data, ensuring `next_tab_id` stays monotonic.
    pub fn from_parts(
        workspaces: Vec<Workspace>,
        active_workspace_id: WorkspaceId,
        tabs: Vec<TabRecord>,
        active_tab_id: Option<TabId>,
    ) -> Self {
        let workspaces = if workspaces.is_empty() {
            vec![Workspace::new("Personal")]
        } else {
            workspaces
        };
        let active_workspace_id = if workspaces.iter().any(|w| w.id == active_workspace_id) {
            active_workspace_id
        } else {
            workspaces[0].id
        };
        let next_tab_id = tabs.iter().map(|t| t.id.0).max().unwrap_or(0) + 1;
        Self {
            next_tab_id,
            workspaces,
            active_workspace_id,
            tabs,
            active_tab_id,
        }
    }

    pub fn active_workspace(&self) -> &Workspace {
        self.workspaces
            .iter()
            .find(|w| w.id == self.active_workspace_id)
            .expect("active workspace always exists")
    }

    /// Creates a new workspace backed by its own isolated `ProfileId(Uuid)` container.
    pub fn create_workspace(&mut self, name: impl Into<String>) -> WorkspaceId {
        let ws = Workspace::new(name);
        let id = ws.id;
        self.workspaces.push(ws);
        id
    }

    /// Switches to the given workspace and returns the active tab to display (if any).
    pub fn switch_workspace(&mut self, id: WorkspaceId) -> Option<TabId> {
        if !self.workspaces.iter().any(|w| w.id == id) {
            return self.active_tab_id;
        }
        self.active_workspace_id = id;
        let current_visible = self.active_tab_id.is_some_and(|tab_id| {
            self.tabs
                .iter()
                .any(|t| t.id == tab_id && (t.is_essential || t.workspace_id == id))
        });
        if current_visible {
            return self.active_tab_id;
        }
        let next = self
            .tabs
            .iter()
            .find(|t| t.workspace_id == id)
            .or_else(|| self.tabs.iter().find(|t| t.is_essential))
            .map(|t| t.id);
        if let Some(next_id) = next {
            self.select_tab(next_id);
        } else {
            self.active_tab_id = None;
        }
        self.active_tab_id
    }

    /// Returns tabs visible in the active workspace ordered as:
    /// 1. Global Essentials
    /// 2. Pinned tabs in the active workspace
    /// 3. Normal tabs in the active workspace
    pub fn visible_tabs_for_active_workspace(&self) -> Vec<&TabRecord> {
        let ws_id = self.active_workspace_id;
        let mut out = Vec::new();
        for tab in &self.tabs {
            if tab.is_essential {
                out.push(tab);
            }
        }
        for tab in &self.tabs {
            if !tab.is_essential && tab.pinned && tab.workspace_id == ws_id {
                out.push(tab);
            }
        }
        for tab in &self.tabs {
            if !tab.is_essential && !tab.pinned && tab.workspace_id == ws_id {
                out.push(tab);
            }
        }
        out
    }

    pub fn active_tab(&self) -> Option<&TabRecord> {
        let id = self.active_tab_id?;
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn tab(&self, id: TabId) -> Option<&TabRecord> {
        self.tabs.iter().find(|t| t.id == id)
    }

    /// Creates a new tab in the active workspace and selects it.
    pub fn new_tab(&mut self, url: Url, title: impl Into<String>) -> TabId {
        let ws = self.active_workspace();
        let workspace_id = ws.id;
        let profile_id = ws.profile_id;
        self.push_tab(url, title, workspace_id, profile_id, false, 0)
    }

    /// Creates a new ephemeral (`temp`) tab with a fresh isolated profile ID.
    pub fn new_ephemeral_tab(
        &mut self,
        url: Url,
        title: impl Into<String>,
        now_secs: u64,
    ) -> TabId {
        let workspace_id = self.active_workspace_id;
        let profile_id = ProfileId::new();
        self.push_tab(url, title, workspace_id, profile_id, true, now_secs)
    }

    fn push_tab(
        &mut self,
        url: Url,
        title: impl Into<String>,
        workspace_id: WorkspaceId,
        profile_id: ProfileId,
        is_ephemeral: bool,
        now_secs: u64,
    ) -> TabId {
        let id = TabId(self.next_tab_id);
        self.next_tab_id += 1;

        if let Some(prev_id) = self.active_tab_id
            && let Some(prev) = self.tabs.iter_mut().find(|t| t.id == prev_id)
            && prev.state == TabLifecycleState::Active
        {
            prev.state = TabLifecycleState::Warm;
        }

        self.tabs.push(TabRecord {
            id,
            workspace_id,
            profile_id,
            origin_url: url.clone(),
            url,
            title: title.into(),
            state: TabLifecycleState::Active,
            pinned: false,
            is_essential: false,
            is_ephemeral,
            is_playing_audio: false,
            last_active_epoch_secs: now_secs,
            can_go_back: false,
            can_go_forward: false,
            loading: false,
        });
        self.active_tab_id = Some(id);
        id
    }

    /// Selects the given tab if it exists.
    pub fn select_tab(&mut self, id: TabId) -> bool {
        if !self.tabs.iter().any(|t| t.id == id) {
            return false;
        }
        if let Some(prev_id) = self.active_tab_id
            && prev_id != id
            && let Some(prev) = self.tabs.iter_mut().find(|t| t.id == prev_id)
            && prev.state == TabLifecycleState::Active
        {
            prev.state = TabLifecycleState::Warm;
        }
        if let Some(next) = self.tabs.iter_mut().find(|t| t.id == id) {
            next.state = TabLifecycleState::Active;
        }
        self.active_tab_id = Some(id);
        true
    }

    /// Updates the tab's lifecycle state explicitly (e.g., after `TrySuspend` or `Close`).
    pub fn mark_tab_state(&mut self, id: TabId, state: TabLifecycleState) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.state = state;
        }
    }

    /// Updates the tab's active audio playback flag.
    pub fn set_tab_audio(&mut self, id: TabId, playing: bool) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.is_playing_audio = playing;
        }
    }

    /// Updates the last-active Unix timestamp for hibernation scheduling.
    pub fn touch_tab(&mut self, id: TabId, now_secs: u64) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.last_active_epoch_secs = now_secs;
        }
    }

    /// Toggles pinned status on a tab (ephemeral tabs cannot be pinned).
    pub fn toggle_pin(&mut self, id: TabId) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
            && !tab.is_ephemeral
        {
            tab.pinned = !tab.pinned;
            if tab.pinned {
                tab.origin_url = tab.url.clone();
            } else {
                tab.is_essential = false;
            }
        }
    }

    /// Toggles global Essential status on a tab (automatically pins it).
    pub fn toggle_essential(&mut self, id: TabId) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
            && !tab.is_ephemeral
        {
            tab.is_essential = !tab.is_essential;
            if tab.is_essential {
                tab.pinned = true;
                tab.origin_url = tab.url.clone();
            }
        }
    }

    /// Resets a pinned or essential tab back to its original URL.
    pub fn reset_pinned_to_origin(&mut self, id: TabId) -> Option<Url> {
        let tab = self.tabs.iter_mut().find(|t| t.id == id)?;
        if !tab.pinned && !tab.is_essential {
            return None;
        }
        tab.url = tab.origin_url.clone();
        Some(tab.origin_url.clone())
    }

    /// Closes a tab and returns the newly selected tab ID (if any).
    pub fn close_tab(&mut self, id: TabId) -> Option<TabId> {
        let pos = self.tabs.iter().position(|t| t.id == id)?;
        self.tabs.remove(pos);

        if self.active_tab_id == Some(id) {
            let next_id = if self.tabs.is_empty() {
                None
            } else {
                let next_pos = pos.min(self.tabs.len() - 1);
                self.tabs[next_pos].state = TabLifecycleState::Active;
                Some(self.tabs[next_pos].id)
            };
            self.active_tab_id = next_id;
        }
        self.active_tab_id
    }

    /// Cycles to the next tab in the list.
    pub fn select_next_tab(&mut self) -> Option<TabId> {
        if self.tabs.is_empty() {
            return None;
        }
        let current = self
            .active_tab_id
            .and_then(|id| self.tabs.iter().position(|t| t.id == id))
            .unwrap_or(0);
        let next = (current + 1) % self.tabs.len();
        let next_id = self.tabs[next].id;
        self.select_tab(next_id);
        Some(next_id)
    }

    /// Cycles to the previous tab in the list.
    pub fn select_prev_tab(&mut self) -> Option<TabId> {
        if self.tabs.is_empty() {
            return None;
        }
        let current = self
            .active_tab_id
            .and_then(|id| self.tabs.iter().position(|t| t.id == id))
            .unwrap_or(0);
        let prev = if current == 0 {
            self.tabs.len() - 1
        } else {
            current - 1
        };
        let prev_id = self.tabs[prev].id;
        self.select_tab(prev_id);
        Some(prev_id)
    }

    /// Applies an `EngineEvent` emitted by the active backend.
    pub fn apply_event(&mut self, event: EngineEvent) {
        match event {
            EngineEvent::TitleChanged { tab, title } => {
                if let Some(record) = self.tabs.iter_mut().find(|t| t.id == tab)
                    && !title.is_empty()
                {
                    record.title = title;
                }
            }
            EngineEvent::UrlChanged { tab, url } => {
                if let Some(record) = self.tabs.iter_mut().find(|t| t.id == tab) {
                    record.url = url;
                }
            }
            EngineEvent::HistoryStateChanged {
                tab,
                can_go_back,
                can_go_forward,
            } => {
                if let Some(record) = self.tabs.iter_mut().find(|t| t.id == tab) {
                    record.can_go_back = can_go_back;
                    record.can_go_forward = can_go_forward;
                }
            }
            EngineEvent::LoadProgress { tab, loading } => {
                if let Some(record) = self.tabs.iter_mut().find(|t| t.id == tab) {
                    record.loading = loading;
                }
            }
            EngineEvent::AudioPlayingChanged { tab, playing } => {
                self.set_tab_audio(tab, playing);
            }
            EngineEvent::NewWindowRequested { .. }
            | EngineEvent::BlockedRequestCounted { .. }
            | EngineEvent::WebProcessTerminated { .. }
            | EngineEvent::ScriptMessage { .. } => {}
        }
    }
}

impl Default for BrowserState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn creates_switches_and_closes_tabs() {
        let mut state = BrowserState::new();
        let t1 = state.new_tab(url("https://example.com"), "Example");
        let t2 = state.new_tab(url("https://rust-lang.org"), "Rust");

        assert_eq!(state.active_tab_id, Some(t2));
        assert_eq!(state.tab(t1).unwrap().state, TabLifecycleState::Warm);
        assert_eq!(state.tab(t2).unwrap().state, TabLifecycleState::Active);

        assert_eq!(state.select_next_tab(), Some(t1));
        assert_eq!(state.select_prev_tab(), Some(t2));

        assert_eq!(state.close_tab(t2), Some(t1));
        assert_eq!(state.tab(t1).unwrap().state, TabLifecycleState::Active);
        assert_eq!(state.close_tab(t1), None);
    }

    #[test]
    fn workspaces_and_hierarchy_ordering() {
        let mut state = BrowserState::new();
        let ws1 = state.active_workspace_id;
        let t_normal = state.new_tab(url("https://news.ycombinator.com"), "HN");
        let t_pin = state.new_tab(url("https://docs.rs"), "Docs");
        state.toggle_pin(t_pin);
        let t_ess = state.new_tab(url("https://github.com"), "GitHub");
        state.toggle_essential(t_ess);

        let visible: Vec<TabId> = state
            .visible_tabs_for_active_workspace()
            .iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(visible, vec![t_ess, t_pin, t_normal]);

        let ws2 = state.create_workspace("Work");
        state.switch_workspace(ws2);
        let visible_ws2: Vec<TabId> = state
            .visible_tabs_for_active_workspace()
            .iter()
            .map(|t| t.id)
            .collect();
        // Essentials are global across workspaces.
        assert_eq!(visible_ws2, vec![t_ess]);

        state.switch_workspace(ws1);
        state.apply_event(EngineEvent::UrlChanged {
            tab: t_pin,
            url: url("https://docs.rs/tokio"),
        });
        assert_eq!(
            state.reset_pinned_to_origin(t_pin).unwrap().as_str(),
            "https://docs.rs/"
        );
    }

    #[test]
    fn applies_engine_events() {
        let mut state = BrowserState::new();
        let t1 = state.new_tab(url("about:blank"), "New Tab");

        state.apply_event(EngineEvent::TitleChanged {
            tab: t1,
            title: "Docs".to_string(),
        });
        state.apply_event(EngineEvent::UrlChanged {
            tab: t1,
            url: url("https://docs.rs/"),
        });
        state.apply_event(EngineEvent::HistoryStateChanged {
            tab: t1,
            can_go_back: true,
            can_go_forward: false,
        });

        let tab = state.tab(t1).unwrap();
        assert_eq!(tab.title, "Docs");
        assert_eq!(tab.url.as_str(), "https://docs.rs/");
        assert!(tab.can_go_back);
        assert!(!tab.can_go_forward);
    }
}
