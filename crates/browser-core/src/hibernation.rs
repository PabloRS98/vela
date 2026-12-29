//! Aggressive-smart 3-state tab hibernation scheduler.
//!
//! - Level 1 (`Active` -> `Cold`): suspend in memory (`TrySuspend`) after 5 min (or 90 s when > 10 live tabs).
//! - Level 2 (`Cold` -> `Discarded`): close renderer and retain metadata after 30 min or under Commit pressure.

use engine_api::{TabId, TabLifecycleState};

use crate::tabs::TabRecord;

/// Configurable thresholds for tab suspension and discarding.
#[derive(Debug, Clone)]
pub struct HibernationConfig {
    pub suspend_after_secs: u64,
    pub suspend_after_secs_many_tabs: u64,
    pub many_tabs_threshold: usize,
    pub discard_after_secs: u64,
    pub low_commit_mb: u64,
}

impl Default for HibernationConfig {
    fn default() -> Self {
        Self {
            suspend_after_secs: 300,
            suspend_after_secs_many_tabs: 90,
            many_tabs_threshold: 10,
            discard_after_secs: 1800,
            low_commit_mb: 1024,
        }
    }
}

/// Lifecycle action recommended by the scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HibernationAction {
    Suspend(TabId),
    Discard(TabId),
}

fn is_protected(tab: &TabRecord, active_tab: Option<TabId>) -> bool {
    Some(tab.id) == active_tab
        || tab.is_playing_audio
        || tab.pinned
        || tab.is_essential
        || tab.is_ephemeral
}

/// Evaluates all tabs and returns suspend/discard actions ordered safely.
pub fn evaluate_hibernation(
    tabs: &[TabRecord],
    active_tab: Option<TabId>,
    now_secs: u64,
    avail_commit_mb: Option<u64>,
    cfg: &HibernationConfig,
) -> Vec<HibernationAction> {
    let live_count = tabs
        .iter()
        .filter(|t| t.state != TabLifecycleState::Discarded)
        .count();
    let suspend_after = if live_count > cfg.many_tabs_threshold {
        cfg.suspend_after_secs_many_tabs
    } else {
        cfg.suspend_after_secs
    };
    let under_commit_pressure = avail_commit_mb.is_some_and(|mb| mb < cfg.low_commit_mb);

    let mut actions = Vec::new();
    let mut pressure_candidates: Vec<(u64, TabId)> = Vec::new();

    for tab in tabs {
        if is_protected(tab, active_tab) {
            continue;
        }
        let idle = now_secs.saturating_sub(tab.last_active_epoch_secs);

        match tab.state {
            TabLifecycleState::Warm => {
                if under_commit_pressure {
                    pressure_candidates.push((tab.last_active_epoch_secs, tab.id));
                } else if idle >= suspend_after {
                    actions.push(HibernationAction::Suspend(tab.id));
                }
            }
            TabLifecycleState::Cold => {
                if under_commit_pressure {
                    pressure_candidates.push((tab.last_active_epoch_secs, tab.id));
                } else if idle >= cfg.discard_after_secs {
                    actions.push(HibernationAction::Discard(tab.id));
                }
            }
            TabLifecycleState::Active | TabLifecycleState::Discarded => {}
        }
    }

    if under_commit_pressure {
        pressure_candidates.sort_by_key(|(last_active, _)| *last_active);
        for (_, id) in pressure_candidates {
            actions.push(HibernationAction::Discard(id));
        }
    }

    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::BrowserState;
    use url::Url;

    fn tab_at(id: u64, state: TabLifecycleState, last_active: u64) -> TabRecord {
        let mut bs = BrowserState::new();
        let ws = bs.active_workspace_id;
        let prof = bs.active_workspace().profile_id;
        let u = Url::parse("https://example.com").unwrap();
        let _ = bs.new_tab(u.clone(), "Ex");
        TabRecord {
            id: TabId(id),
            workspace_id: ws,
            profile_id: prof,
            url: u.clone(),
            title: "Ex".into(),
            state,
            pinned: false,
            is_essential: false,
            is_ephemeral: false,
            is_playing_audio: false,
            last_active_epoch_secs: last_active,
            origin_url: u,
            can_go_back: false,
            can_go_forward: false,
            loading: false,
        }
    }

    #[test]
    fn protects_active_audio_pinned_essential_and_ephemeral() {
        let cfg = HibernationConfig::default();
        let mut audio = tab_at(2, TabLifecycleState::Warm, 0);
        audio.is_playing_audio = true;
        let mut pinned = tab_at(3, TabLifecycleState::Warm, 0);
        pinned.pinned = true;
        let mut essential = tab_at(4, TabLifecycleState::Warm, 0);
        essential.is_essential = true;
        let mut eph = tab_at(5, TabLifecycleState::Warm, 0);
        eph.is_ephemeral = true;
        let tabs = vec![
            tab_at(1, TabLifecycleState::Active, 0),
            audio,
            pinned,
            essential,
            eph,
        ];
        assert!(evaluate_hibernation(&tabs, Some(TabId(1)), 10_000, Some(200), &cfg).is_empty());
    }

    #[test]
    fn suspends_at_300s_or_90s_when_many_tabs() {
        let cfg = HibernationConfig::default();
        let tabs = vec![
            tab_at(1, TabLifecycleState::Active, 1000),
            tab_at(2, TabLifecycleState::Warm, 850),
        ];
        assert!(evaluate_hibernation(&tabs, Some(TabId(1)), 1000, Some(4096), &cfg).is_empty());
        assert_eq!(
            evaluate_hibernation(&tabs, Some(TabId(1)), 1200, Some(4096), &cfg),
            vec![HibernationAction::Suspend(TabId(2))]
        );

        let many: Vec<TabRecord> = (1..=12)
            .map(|i| {
                let state = if i == 1 {
                    TabLifecycleState::Active
                } else {
                    TabLifecycleState::Warm
                };
                tab_at(i, state, if i == 2 { 100 } else { 200 })
            })
            .collect();
        let actions = evaluate_hibernation(&many, Some(TabId(1)), 200, Some(4096), &cfg);
        assert_eq!(actions, vec![HibernationAction::Suspend(TabId(2))]);
    }

    #[test]
    fn discards_cold_tabs_and_under_commit_pressure() {
        let cfg = HibernationConfig::default();
        let tabs = vec![
            tab_at(1, TabLifecycleState::Active, 2000),
            tab_at(2, TabLifecycleState::Cold, 100),
            tab_at(3, TabLifecycleState::Warm, 50),
        ];
        assert_eq!(
            evaluate_hibernation(&tabs, Some(TabId(1)), 2000, Some(4096), &cfg),
            vec![
                HibernationAction::Discard(TabId(2)),
                HibernationAction::Suspend(TabId(3)),
            ]
        );
        // Under low commit, oldest eligible tab (3) is discarded first.
        assert_eq!(
            evaluate_hibernation(&tabs, Some(TabId(1)), 2000, Some(512), &cfg),
            vec![
                HibernationAction::Discard(TabId(3)),
                HibernationAction::Discard(TabId(2)),
            ]
        );
    }
}
