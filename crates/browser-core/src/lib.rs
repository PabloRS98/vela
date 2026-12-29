//! Platform-agnostic browser core (`Send + Sync`).
//!
//! Owns tab trees, workspaces, split-view layout geometry, 4-state hibernation
//! scheduling, profile registries, URL normalization, open JSON persistence,
//! command palette search, and dual-output content filter compilation.

pub mod hibernation;
pub mod persistence;
pub mod tabs;
pub mod url_input;

pub use hibernation::{HibernationAction, HibernationConfig, evaluate_hibernation};
pub use persistence::{PersistedSession, load_session, save_session_atomic};
pub use tabs::{BrowserState, TabRecord, Workspace};
pub use url_input::{SearchEngine, normalize_user_input};
