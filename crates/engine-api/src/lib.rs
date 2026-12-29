//! Platform-agnostic web engine traits, capability declarations, and events.
//!
//! Web engine instances are intentionally `!Send` and confined to the OS UI thread;
//! `browser-core` communicates with them via message passing.

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;
use uuid::Uuid;

/// Stable identifier for an open or hibernated tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TabId(pub u64);

/// Stable identifier for a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkspaceId(pub Uuid);

/// Stable identifier for an isolated browser profile/container.
///
/// Maps 1:1 to `CoreWebView2ControllerOptions::ProfileName` (prefixed UUID) on Windows,
/// `WKWebsiteDataStore(forIdentifier:)` on macOS 14+, and flat 1-level cache dirs on Linux/CEF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProfileId(pub Uuid);

impl ProfileId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    /// Returns a filesystem- and WebView2-safe internal profile identifier.
    pub fn as_internal_name(&self) -> String {
        format!("vela_{}", self.0.simple())
    }
}

impl Default for ProfileId {
    fn default() -> Self {
        Self::new()
    }
}

/// Device-independent logical rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Physical viewport rectangle with scale factor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale_factor: f32,
}

/// Storage isolation mode chosen immutably when a view is created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StorageMode {
    Persistent(ProfileId),
    Ephemeral,
}

/// Explicit 4-state tab lifecycle matching both WebView2 and WebKit realities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabLifecycleState {
    Active,
    Warm,
    Cold,
    Discarded,
}

/// Opaque engine-specific state blob captured prior to discarding a tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpaqueSessionBlob {
    pub engine_tag: String,
    pub bytes: Vec<u8>,
}

/// Network filtering strategy supported by the active backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkFilterCapability {
    ImperativePerRequest { supports_synthetic_response: bool },
    DeclarativeRuleLists { max_rules_per_list: usize },
}

/// DRM capability exposed by the active backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrmCapability {
    PlayReady,
    Widevine,
    FairPlayOnly,
    None,
}

/// Runtime capabilities declared by a concrete engine backend.
#[derive(Debug, Clone)]
pub struct EngineCapabilities {
    pub network_filter: NetworkFilterCapability,
    pub supports_in_memory_freeze: bool,
    pub deterministic_process_kill: bool,
    pub min_hibernate_threshold_mb: u32,
    pub supports_native_audio_mute: bool,
    pub supports_blocked_counter: bool,
    pub supports_osr_textures: bool,
    pub drm: DrmCapability,
    pub supports_webrtc: bool,
}

/// List-driven content filter update produced by `browser-core`.
#[derive(Debug, Clone)]
pub enum ContentFilterUpdate {
    ImperativeSnapshot {
        flatbuffers_path: PathBuf,
        allowlisted_hosts: BTreeSet<String>,
    },
    DeclarativePartitions {
        partitions: Vec<DeclarativeRulePartition>,
        allowlisted_hosts: BTreeSet<String>,
    },
}

/// Single JSON rule partition for WebKit content rule lists (≤ 150,000 rules).
#[derive(Debug, Clone)]
pub struct DeclarativeRulePartition {
    pub id: String,
    pub json_rules: String,
}

/// JavaScript execution world for injected user scripts / cosmetic filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptWorld {
    Isolated,
    Main,
}

/// When an injected user script runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptInjectionTime {
    DocumentStart,
    DocumentEnd,
}

/// Specification for a persistent user script or cosmetic stylesheet helper.
#[derive(Debug, Clone)]
pub struct UserScriptSpec {
    pub id: String,
    pub source: String,
    pub world: ScriptWorld,
    pub injection_time: ScriptInjectionTime,
    pub all_frames: bool,
}

/// Outcome of attempting Level-1 in-memory tab freezing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreezeOutcome {
    FrozenInMemory,
    Unsupported,
}

/// Configuration passed when creating a new web view instance.
#[derive(Debug, Clone)]
pub struct WebViewCreateConfig {
    pub storage: StorageMode,
    pub initial_bounds: ViewportRect,
    pub initial_url: Option<Url>,
    pub restore_state: Option<OpaqueSessionBlob>,
    pub dark_mode: bool,
}

/// Commands dispatched from `browser-core` to the `!Send` UI-thread engine host.
#[derive(Debug, Clone)]
pub enum EngineCommand {
    Navigate { tab: TabId, url: Url },
    GoBack { tab: TabId },
    GoForward { tab: TabId },
    Reload { tab: TabId },
    Stop { tab: TabId },
    CloseTab { tab: TabId },
    SetVisible { tab: TabId, visible: bool },
    SetBounds { tab: TabId, rect: ViewportRect },
    SetOverlayOccluded { tab: TabId, occluded: bool },
}

/// Events emitted by the engine backend back to `browser-core`.
#[derive(Debug, Clone)]
pub enum EngineEvent {
    TitleChanged {
        tab: TabId,
        title: String,
    },
    UrlChanged {
        tab: TabId,
        url: Url,
    },
    HistoryStateChanged {
        tab: TabId,
        can_go_back: bool,
        can_go_forward: bool,
    },
    LoadProgress {
        tab: TabId,
        loading: bool,
    },
    NewWindowRequested {
        opener: TabId,
        url: Url,
        user_gesture: bool,
    },
    BlockedRequestCounted {
        tab: TabId,
        delta: u32,
    },
    AudioPlayingChanged {
        tab: TabId,
        playing: bool,
    },
    WebProcessTerminated {
        tab: TabId,
        intentional: bool,
    },
    ScriptMessage {
        tab: TabId,
        channel: String,
        payload: String,
    },
}

/// Errors returned by engine backends.
#[derive(Debug, Error)]
pub enum EngineError {
    #[error("capability not supported by this engine backend")]
    Unsupported,
    #[error("profile still has active views and cannot be deleted")]
    ProfileInUse,
    #[error("failed to compile content rules: {0}")]
    RuleCompilationFailed(String),
    #[error("native engine error: {0}")]
    Backend(String),
}

/// Main web engine trait. Confined strictly to the OS UI thread (`!Send`).
pub trait WebEngine {
    type ParentHost;
    type View: WebViewInstance;

    fn capabilities(&self) -> &EngineCapabilities;

    fn apply_content_filters(&mut self, update: ContentFilterUpdate) -> Result<(), EngineError>;

    fn create_view(
        &mut self,
        parent: &Self::ParentHost,
        tab: TabId,
        config: WebViewCreateConfig,
    ) -> Result<Self::View, EngineError>;

    fn delete_profile_data(&mut self, profile: ProfileId) -> Result<(), EngineError>;
}

/// Control handle for a single live web view instance (`!Send`, UI thread only).
pub trait WebViewInstance {
    fn navigate(&mut self, url: &Url) -> Result<(), EngineError>;
    fn go_back(&mut self) -> Result<(), EngineError>;
    fn go_forward(&mut self) -> Result<(), EngineError>;
    fn reload(&mut self) -> Result<(), EngineError>;
    fn stop(&mut self) -> Result<(), EngineError>;

    fn set_bounds(&mut self, rect: ViewportRect) -> Result<(), EngineError>;
    fn set_visible(&mut self, visible: bool) -> Result<(), EngineError>;
    fn set_overlay_occluded(&mut self, occluded: bool) -> Result<(), EngineError>;
    fn set_muted(&mut self, muted: bool) -> Result<(), EngineError>;

    fn try_freeze(&mut self) -> Result<FreezeOutcome, EngineError>;
    fn resume(&mut self) -> Result<(), EngineError>;
    fn capture_session_state(&mut self) -> Result<Option<OpaqueSessionBlob>, EngineError>;

    fn set_user_scripts(&mut self, scripts: &[UserScriptSpec]) -> Result<(), EngineError>;
    fn eval_script(&mut self, script: &str, world: ScriptWorld) -> Result<(), EngineError>;
}
