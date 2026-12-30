//! Direct Win32 + Direct2D / DirectWrite browser chrome.
//!
//! Fluent 2 aesthetic (Mica Alt, Segoe UI Variable, Dark/Light mode),
//! hierarchical vertical sidebar (Essentials, Pinned, Workspaces, Ephemeral),
//! Compact Mode (`Ctrl+B`), 3-state hibernation timer, and open JSON persistence.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use browser_core::{
    BrowserState, HibernationAction, HibernationConfig, SearchEngine, evaluate_hibernation,
    load_session, normalize_user_input, save_session_atomic,
};
use engine_api::{TabId, TabLifecycleState, ViewportRect, WorkspaceId};
use engine_webview2::{
    TabCallbackEvent, WM_VELA_ACCEL_BACK, WM_VELA_ACCEL_CLOSE_TAB, WM_VELA_ACCEL_EPHEMERAL_TAB,
    WM_VELA_ACCEL_FOCUS_URL, WM_VELA_ACCEL_FORWARD, WM_VELA_ACCEL_NEW_TAB, WM_VELA_ACCEL_NEXT_TAB,
    WM_VELA_ACCEL_PREV_TAB, WM_VELA_ACCEL_RELOAD, WM_VELA_ACCEL_TOGGLE_SIDEBAR, WM_VELA_ENV_READY,
    WM_VELA_TAB_UPDATED, WebView2Host,
};
use platform_win::{
    apply_dark_mode, apply_mica_alt, apply_rounded_corners, available_commit_mb, catch_ffi_panic,
    extend_frame_for_custom_titlebar, handle_nccalcsize, handle_nchittest, is_system_dark_mode,
    scale_dip, set_window_cloaked,
};
use url::Url;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateSolidBrush, EndPaint, HBRUSH, HDC, InvalidateRect,
    PAINTSTRUCT, SetBkColor, SetTextColor, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::EM_SETSEL;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_RETURN};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CW_USEDEFAULT, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, GetClientRect, GetMessageW, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, HTMAXBUTTON, IDC_ARROW, IsZoomed, KillTimer, LoadCursorW,
    MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW, SW_MAXIMIZE, SW_MINIMIZE,
    SW_RESTORE, SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SendMessageW, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_APP, WM_CHAR, WM_CTLCOLOREDIT, WM_DESTROY, WM_DPICHANGED, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_PAINT,
    WM_RBUTTONUP, WM_SIZE, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows_core::{HSTRING, PCWSTR, w};
use windows_numerics::Vector2;

const SIDEBAR_WIDTH_DIP: i32 = 228;
const TOOLBAR_HEIGHT_DIP: i32 = 42;
const WS_ROW_HEIGHT_DIP: i32 = 30;
const TAB_ROW_HEIGHT_DIP: i32 = 32;
const SECTION_HEADER_HEIGHT_DIP: i32 = 22;
const CAPTION_BTN_WIDTH_DIP: i32 = 46;
const HIBERNATION_TIMER_ID: usize = 1;
const HIBERNATION_INTERVAL_MS: u32 = 30_000;
const WM_VELA_URL_SUBMIT: u32 = WM_APP + 20;
const WM_VELA_UPDATE_STATE: u32 = WM_APP + 21;
const UPDATE_BANNER_HEIGHT_DIP: i32 = 30;
const SETTINGS_BTN_HEIGHT_DIP: i32 = 32;

const MENU_PIN: usize = 1;
const MENU_ESSENTIAL: usize = 2;
const MENU_RESET_URL: usize = 3;
const MENU_CLOSE: usize = 4;

const NEW_TAB_HTML_DARK: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>New Tab — Vela</title>
<style>
  body {
    margin: 0; height: 100vh; display: flex; flex-direction: column;
    align-items: center; justify-content: center; gap: 18px;
    background: #1f1f1f; color: #f3f3f3;
    font-family: "Segoe UI Variable", "Segoe UI", system-ui, sans-serif;
  }
  h1 { font-size: 32px; font-weight: 600; margin: 0; letter-spacing: -0.02em; }
  p { margin: 0; color: #a0a0a0; font-size: 14px; }
  .links { display: flex; gap: 12px; margin-top: 8px; }
  a {
    color: #e5e5e5; text-decoration: none; font-size: 13px;
    padding: 8px 14px; border-radius: 8px;
    background: #2b2b2b; border: 1px solid #3a3a3a;
  }
  a:hover { background: #363636; }
</style>
</head>
<body>
  <h1>Vela</h1>
  <p>Ultralight · Private · Fast</p>
  <div class="links">
    <a href="https://duckduckgo.com">DuckDuckGo</a>
    <a href="https://github.com">GitHub</a>
    <a href="https://www.rust-lang.org">Rust</a>
  </div>
</body>
</html>"#;

const NEW_TAB_HTML_LIGHT: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>New Tab — Vela</title>
<style>
  body {
    margin: 0; height: 100vh; display: flex; flex-direction: column;
    align-items: center; justify-content: center; gap: 18px;
    background: #f3f3f3; color: #1b1b1b;
    font-family: "Segoe UI Variable", "Segoe UI", system-ui, sans-serif;
  }
  h1 { font-size: 32px; font-weight: 600; margin: 0; letter-spacing: -0.02em; }
  p { margin: 0; color: #5f5f5f; font-size: 14px; }
  .links { display: flex; gap: 12px; margin-top: 8px; }
  a {
    color: #1b1b1b; text-decoration: none; font-size: 13px;
    padding: 8px 14px; border-radius: 8px;
    background: #ffffff; border: 1px solid #dedede;
  }
  a:hover { background: #eaeaea; }
</style>
</head>
<body>
  <h1>Vela</h1>
  <p>Ultralight · Private · Fast</p>
  <div class="links">
    <a href="https://duckduckgo.com">DuckDuckGo</a>
    <a href="https://github.com">GitHub</a>
    <a href="https://www.rust-lang.org">Rust</a>
  </div>
</body>
</html>"#;

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn default_session_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Vela").join("session.json")
    } else {
        std::env::temp_dir().join("Vela").join("session.json")
    }
}

enum SidebarHit {
    Workspace(WorkspaceId),
    NewWorkspace,
    Tab(TabId, bool),
    UpdateBanner,
    SettingsButton,
}

#[derive(Debug, Clone)]
enum UpdateUiState {
    Idle,
    Checking,
    UpToDate { latest: String },
    Available(updater::UpdateInfo),
    Downloading { version: String },
    Error(String),
    ReadyToRestart,
}

fn post_update_state(hwnd_raw: isize, slot: &Arc<Mutex<Option<UpdateUiState>>>, st: UpdateUiState) {
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(st);
        drop(guard);
        unsafe {
            let _ = PostMessageW(
                Some(HWND(hwnd_raw as *mut core::ffi::c_void)),
                WM_VELA_UPDATE_STATE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

fn spawn_update_check(hwnd_raw: isize, slot: Arc<Mutex<Option<UpdateUiState>>>) {
    post_update_state(hwnd_raw, &slot, UpdateUiState::Checking);
    std::thread::spawn(move || {
        let next = match updater::check_for_updates(env!("CARGO_PKG_VERSION")) {
            Ok(updater::UpdateCheckOutcome::Available(info)) => UpdateUiState::Available(info),
            Ok(updater::UpdateCheckOutcome::UpToDate { latest, .. }) => {
                UpdateUiState::UpToDate { latest }
            }
            Err(err) => UpdateUiState::Error(err),
        };
        post_update_state(hwnd_raw, &slot, next);
    });
}

fn spawn_update_apply(
    hwnd_raw: isize,
    slot: Arc<Mutex<Option<UpdateUiState>>>,
    info: updater::UpdateInfo,
) {
    post_update_state(
        hwnd_raw,
        &slot,
        UpdateUiState::Downloading {
            version: info.version.clone(),
        },
    );
    std::thread::spawn(move || {
        let next = match updater::download_and_apply_update(&info) {
            Ok(()) => UpdateUiState::ReadyToRestart,
            Err(err) => UpdateUiState::Error(err),
        };
        post_update_state(hwnd_raw, &slot, next);
    });
}

struct WindowApp {
    hwnd: HWND,
    url_edit: HWND,
    edit_brush: HBRUSH,
    dark_mode: bool,
    sidebar_collapsed: bool,
    search_engine: SearchEngine,
    session_path: PathBuf,
    hibernation_cfg: HibernationConfig,
    state: BrowserState,
    engine: Rc<RefCell<WebView2Host>>,
    d2d_factory: ID2D1Factory,
    render_target: Option<ID2D1HwndRenderTarget>,
    text_format: IDWriteTextFormat,
    small_format: IDWriteTextFormat,
    title_format: IDWriteTextFormat,
    cloaked: bool,
    auto_check_updates: bool,
    settings_open: bool,
    update_state: UpdateUiState,
    shared_update_state: Arc<Mutex<Option<UpdateUiState>>>,
}

impl WindowApp {
    fn dpi(&self) -> u32 {
        unsafe { GetDpiForWindow(self.hwnd) }.max(96)
    }

    fn client_rect(&self) -> RECT {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        rc
    }

    fn sidebar_width_px(&self) -> i32 {
        if self.sidebar_collapsed {
            0
        } else {
            scale_dip(SIDEBAR_WIDTH_DIP, self.dpi())
        }
    }

    fn viewport_bounds(&self) -> ViewportRect {
        let dpi = self.dpi();
        let rc = self.client_rect();
        let sidebar_w = self.sidebar_width_px();
        let toolbar_h = scale_dip(TOOLBAR_HEIGHT_DIP, dpi);
        ViewportRect {
            x: sidebar_w,
            y: toolbar_h,
            width: (rc.right - sidebar_w).max(1),
            height: (rc.bottom - toolbar_h).max(1),
            scale_factor: dpi as f32 / 96.0,
        }
    }

    fn max_button_rect(&self) -> RECT {
        let dpi = self.dpi();
        let rc = self.client_rect();
        let btn_w = scale_dip(CAPTION_BTN_WIDTH_DIP, dpi);
        let toolbar_h = scale_dip(TOOLBAR_HEIGHT_DIP, dpi);
        RECT {
            left: rc.right - btn_w * 2,
            top: 0,
            right: rc.right - btn_w,
            bottom: toolbar_h,
        }
    }

    fn layout_controls(&self) {
        let dpi = self.dpi();
        let rc = self.client_rect();
        let sidebar_w = self.sidebar_width_px();
        let toolbar_h = scale_dip(TOOLBAR_HEIGHT_DIP, dpi);
        let btn_w = scale_dip(CAPTION_BTN_WIDTH_DIP, dpi);
        let nav_w = scale_dip(32 * 4 + 12, dpi);
        let edit_x = sidebar_w + nav_w;
        let edit_w = (rc.right - btn_w * 3 - scale_dip(16, dpi) - edit_x).max(60);
        let edit_h = scale_dip(24, dpi);
        let edit_y = (toolbar_h - edit_h) / 2;

        unsafe {
            let _ = SetWindowPos(
                self.url_edit,
                None,
                edit_x,
                edit_y,
                edit_w,
                edit_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }

        let bounds = self.viewport_bounds();
        self.engine
            .borrow()
            .show_only(self.state.active_tab_id, bounds);
    }

    fn save_session(&self) {
        if let Err(err) = save_session_atomic(
            &self.session_path,
            &self.state,
            &self.search_engine,
            self.auto_check_updates,
        ) {
            tracing::warn!("Failed to save session: {err}");
        }
    }

    fn sync_url_bar(&self) {
        let text = self
            .state
            .active_tab()
            .map(|t| {
                let s = t.url.as_str();
                if s == "about:blank" { "" } else { s }
            })
            .unwrap_or("");
        let wide = HSTRING::from(text);
        unsafe {
            let _ = SetWindowTextW(self.url_edit, PCWSTR(wide.as_ptr()));
        }
    }

    fn new_tab_html(&self) -> String {
        if self.dark_mode {
            NEW_TAB_HTML_DARK.to_string()
        } else {
            NEW_TAB_HTML_LIGHT.to_string()
        }
    }

    fn materialize_tab(&mut self, id: TabId) {
        if !self.engine.borrow().is_ready() {
            return;
        }
        let bounds = self.viewport_bounds();
        if self.engine.borrow().has_live_view(id) {
            if self
                .state
                .tab(id)
                .is_some_and(|t| t.state == TabLifecycleState::Cold)
            {
                self.engine.borrow().resume_tab(id, bounds);
            }
            self.state.mark_tab_state(id, TabLifecycleState::Active);
            self.state.touch_tab(id, now_epoch_secs());
            self.engine.borrow().show_only(Some(id), bounds);
            return;
        }

        let Some(tab) = self.state.tab(id).cloned() else {
            return;
        };
        let (initial_url, initial_html) = if tab.url.as_str() == "about:blank" {
            (None, Some(self.new_tab_html()))
        } else {
            (Some(tab.url), None)
        };
        let _ = WebView2Host::create_tab_view(
            Rc::clone(&self.engine),
            tab.id,
            tab.profile_id,
            tab.is_ephemeral,
            bounds,
            self.dark_mode,
            initial_url,
            initial_html,
        );
        self.state.mark_tab_state(id, TabLifecycleState::Active);
        self.state.touch_tab(id, now_epoch_secs());
    }

    fn open_new_tab(&mut self, initial_url: Option<Url>, is_ephemeral: bool) {
        let now = now_epoch_secs();
        let url = initial_url
            .clone()
            .unwrap_or_else(|| Url::parse("about:blank").expect("valid about:blank"));
        let tab_id = if is_ephemeral {
            self.state.new_ephemeral_tab(url, "Temp Tab", now)
        } else {
            let id = self.state.new_tab(url, "New Tab");
            self.state.touch_tab(id, now);
            id
        };
        let bounds = self.viewport_bounds();
        self.engine.borrow().show_only(None, bounds);
        self.materialize_tab(tab_id);
        self.sync_url_bar();
        self.save_session();
        self.invalidate();
    }

    fn close_tab(&mut self, id: TabId) {
        self.engine.borrow_mut().close_tab(id);
        let next = self.state.close_tab(id);
        if next.is_none() {
            self.save_session();
            unsafe {
                PostQuitMessage(0);
            }
            return;
        }
        if let Some(next_id) = next {
            self.materialize_tab(next_id);
        }
        self.sync_url_bar();
        self.save_session();
        self.invalidate();
    }

    fn select_tab(&mut self, id: TabId) {
        if self.state.select_tab(id) {
            self.materialize_tab(id);
            self.sync_url_bar();
            self.invalidate();
        }
    }

    fn toggle_sidebar(&mut self) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        self.layout_controls();
        self.invalidate();
    }

    fn create_and_switch_workspace(&mut self) {
        let name = format!("Space {}", self.state.workspaces.len() + 1);
        let ws_id = self.state.create_workspace(name);
        let _ = self.state.switch_workspace(ws_id);
        if self.state.active_tab_id.is_none() {
            self.open_new_tab(None, false);
        } else if let Some(id) = self.state.active_tab_id {
            self.materialize_tab(id);
            self.sync_url_bar();
            self.save_session();
            self.invalidate();
        }
    }

    fn switch_workspace_by_id(&mut self, id: engine_api::WorkspaceId) {
        if self.state.active_workspace_id == id {
            return;
        }
        let next = self.state.switch_workspace(id);
        if let Some(tab_id) = next {
            self.materialize_tab(tab_id);
        } else {
            self.open_new_tab(None, false);
            return;
        }
        self.sync_url_bar();
        self.save_session();
        self.invalidate();
    }

    fn run_hibernation_tick(&mut self) {
        let now = now_epoch_secs();
        let tab_ids: Vec<TabId> = self.state.tabs.iter().map(|t| t.id).collect();
        for id in tab_ids {
            let playing = self.engine.borrow().is_tab_playing_audio(id);
            self.state.set_tab_audio(id, playing);
        }
        let avail_commit = available_commit_mb();
        let actions = evaluate_hibernation(
            &self.state.tabs,
            self.state.active_tab_id,
            now,
            avail_commit,
            &self.hibernation_cfg,
        );
        let mut changed = false;
        for action in actions {
            match action {
                HibernationAction::Suspend(id) => {
                    if self.engine.borrow().has_live_view(id) {
                        self.engine.borrow().suspend_tab(id);
                        self.state.mark_tab_state(id, TabLifecycleState::Cold);
                        changed = true;
                    }
                }
                HibernationAction::Discard(id) => {
                    if self.engine.borrow().has_live_view(id) {
                        self.engine.borrow_mut().close_tab(id);
                    }
                    self.state.mark_tab_state(id, TabLifecycleState::Discarded);
                    changed = true;
                }
            }
        }
        if changed {
            self.invalidate();
        }
    }

    fn navigate_from_url_bar(&mut self) {
        let len = unsafe { GetWindowTextLengthW(self.url_edit) };
        let mut buf = vec![0u16; (len as usize) + 1];
        unsafe {
            GetWindowTextW(self.url_edit, &mut buf);
        }
        let raw = String::from_utf16_lossy(&buf[..len as usize]);
        let url = normalize_user_input(&raw, self.search_engine.template());

        if let Some(active_id) = self.state.active_tab_id {
            if let Some(tab) = self.engine.borrow().tab(active_id) {
                let _ = tab.navigate(&url);
            }
            self.state.apply_event(engine_api::EngineEvent::UrlChanged {
                tab: active_id,
                url,
            });
            self.state.touch_tab(active_id, now_epoch_secs());
            self.sync_url_bar();
            self.save_session();
        }
    }

    fn show_tab_context_menu(&mut self, id: TabId, x: i32, y: i32) {
        let Some(tab) = self.state.tab(id) else {
            return;
        };
        let pin_label = if tab.pinned {
            w!("Unpin tab")
        } else {
            w!("Pin tab")
        };
        let ess_label = if tab.is_essential {
            w!("Remove Essential")
        } else {
            w!("Mark as Essential")
        };
        let can_reset = tab.pinned || tab.is_essential;

        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let _ = AppendMenuW(menu, MF_STRING, MENU_PIN, pin_label);
            let _ = AppendMenuW(menu, MF_STRING, MENU_ESSENTIAL, ess_label);
            if can_reset {
                let _ = AppendMenuW(menu, MF_STRING, MENU_RESET_URL, w!("Reset to original URL"));
            }
            let _ = AppendMenuW(menu, MF_STRING, MENU_CLOSE, w!("Close tab"));

            let mut pt = POINT { x, y };
            let _ = ClientToScreen(self.hwnd, &mut pt);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                None,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);

            match cmd.0 as usize {
                MENU_PIN => {
                    self.state.toggle_pin(id);
                    self.save_session();
                    self.invalidate();
                }
                MENU_ESSENTIAL => {
                    self.state.toggle_essential(id);
                    self.save_session();
                    self.invalidate();
                }
                MENU_RESET_URL => {
                    if let Some(origin) = self.state.reset_pinned_to_origin(id) {
                        if let Some(view) = self.engine.borrow().tab(id) {
                            let _ = view.navigate(&origin);
                        }
                        if self.state.active_tab_id == Some(id) {
                            self.sync_url_bar();
                        }
                        self.save_session();
                        self.invalidate();
                    }
                }
                MENU_CLOSE => self.close_tab(id),
                _ => {}
            }
        }
    }

    fn hit_test_sidebar(&self, x: i32, y: i32) -> Option<SidebarHit> {
        let sidebar_w = self.sidebar_width_px();
        if sidebar_w == 0 || x >= sidebar_w {
            return None;
        }
        let dpi = self.dpi();
        let rc = self.client_rect();
        let settings_h = scale_dip(SETTINGS_BTN_HEIGHT_DIP, dpi);
        let settings_top = rc.bottom - settings_h - 8;
        if y >= settings_top && y <= rc.bottom - 8 && x >= 8 && x <= sidebar_w - 8 {
            return Some(SidebarHit::SettingsButton);
        }
        if matches!(self.update_state, UpdateUiState::Available(_)) {
            let banner_h = scale_dip(UPDATE_BANNER_HEIGHT_DIP, dpi);
            let banner_top = settings_top - banner_h - 6;
            if y >= banner_top && y <= settings_top - 6 && x >= 8 && x <= sidebar_w - 8 {
                return Some(SidebarHit::UpdateBanner);
            }
        }
        let toolbar_h = scale_dip(TOOLBAR_HEIGHT_DIP, dpi);
        let ws_h = scale_dip(WS_ROW_HEIGHT_DIP, dpi);
        let header_h = scale_dip(SECTION_HEADER_HEIGHT_DIP, dpi);
        let tab_h = scale_dip(TAB_ROW_HEIGHT_DIP, dpi);

        // Workspace strip directly below header.
        if y >= toolbar_h && y < toolbar_h + ws_h {
            let ws_count = self.state.workspaces.len();
            let add_w = scale_dip(26, dpi);
            if x >= sidebar_w - add_w - 6 {
                return Some(SidebarHit::NewWorkspace);
            }
            if ws_count > 0 {
                let avail = (sidebar_w - add_w - 14).max(1);
                let pill_w = (avail / ws_count as i32).max(1);
                let idx = ((x - 8) / pill_w) as usize;
                if let Some(ws) = self.state.workspaces.get(idx) {
                    return Some(SidebarHit::Workspace(ws.id));
                }
            }
            return None;
        }

        // Hierarchical tab rows.
        let visible = self.state.visible_tabs_for_active_workspace();
        let mut cursor_y = toolbar_h + ws_h + 4;

        let mut last_section = 0u8;
        for tab in visible {
            let section = if tab.is_essential {
                1
            } else if tab.pinned {
                2
            } else {
                3
            };
            if section != last_section {
                cursor_y += header_h;
                last_section = section;
            }
            if y >= cursor_y && y < cursor_y + tab_h {
                return Some(SidebarHit::Tab(tab.id, x >= sidebar_w - 30));
            }
            cursor_y += tab_h + 2;
        }
        None
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn ensure_render_target(&mut self) -> Option<ID2D1HwndRenderTarget> {
        if self.render_target.is_none() {
            let rc = self.client_rect();
            let size = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
                width: (rc.right - rc.left).max(1) as u32,
                height: (rc.bottom - rc.top).max(1) as u32,
            };
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES::default();
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: self.hwnd,
                pixelSize: size,
                ..Default::default()
            };
            if let Ok(rt) = unsafe {
                self.d2d_factory
                    .CreateHwndRenderTarget(&rt_props, &hwnd_props)
            } {
                self.render_target = Some(rt);
            }
        }
        self.render_target.clone()
    }

    fn paint(&mut self) {
        let Some(rt) = self.ensure_render_target() else {
            return;
        };
        let dpi = self.dpi();
        let rc = self.client_rect();
        let sidebar_w = self.sidebar_width_px() as f32;
        let toolbar_h = scale_dip(TOOLBAR_HEIGHT_DIP, dpi) as f32;
        let ws_h = scale_dip(WS_ROW_HEIGHT_DIP, dpi) as f32;
        let header_h = scale_dip(SECTION_HEADER_HEIGHT_DIP, dpi) as f32;
        let tab_h = scale_dip(TAB_ROW_HEIGHT_DIP, dpi) as f32;
        let btn_w = scale_dip(CAPTION_BTN_WIDTH_DIP, dpi) as f32;
        let width = rc.right as f32;
        let height = rc.bottom as f32;

        let (bg, sidebar_bg, active_bg, border, text_col, muted_col) = if self.dark_mode {
            (
                D2D1_COLOR_F {
                    r: 0.125,
                    g: 0.125,
                    b: 0.125,
                    a: 1.0,
                },
                D2D1_COLOR_F {
                    r: 0.105,
                    g: 0.105,
                    b: 0.105,
                    a: 1.0,
                },
                D2D1_COLOR_F {
                    r: 0.21,
                    g: 0.21,
                    b: 0.21,
                    a: 1.0,
                },
                D2D1_COLOR_F {
                    r: 0.23,
                    g: 0.23,
                    b: 0.23,
                    a: 1.0,
                },
                D2D1_COLOR_F {
                    r: 0.95,
                    g: 0.95,
                    b: 0.95,
                    a: 1.0,
                },
                D2D1_COLOR_F {
                    r: 0.62,
                    g: 0.62,
                    b: 0.62,
                    a: 1.0,
                },
            )
        } else {
            (
                D2D1_COLOR_F {
                    r: 0.95,
                    g: 0.95,
                    b: 0.95,
                    a: 1.0,
                },
                D2D1_COLOR_F {
                    r: 0.915,
                    g: 0.915,
                    b: 0.915,
                    a: 1.0,
                },
                D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                D2D1_COLOR_F {
                    r: 0.84,
                    g: 0.84,
                    b: 0.84,
                    a: 1.0,
                },
                D2D1_COLOR_F {
                    r: 0.1,
                    g: 0.1,
                    b: 0.1,
                    a: 1.0,
                },
                D2D1_COLOR_F {
                    r: 0.4,
                    g: 0.4,
                    b: 0.4,
                    a: 1.0,
                },
            )
        };

        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(self.hwnd, &mut ps);
            rt.BeginDraw();
            rt.Clear(Some(&bg));

            if let (Ok(sb_brush), Ok(act_brush), Ok(brd_brush), Ok(txt_brush), Ok(mut_brush)) = (
                rt.CreateSolidColorBrush(&sidebar_bg, None),
                rt.CreateSolidColorBrush(&active_bg, None),
                rt.CreateSolidColorBrush(&border, None),
                rt.CreateSolidColorBrush(&text_col, None),
                rt.CreateSolidColorBrush(&muted_col, None),
            ) {
                if !self.sidebar_collapsed {
                    rt.FillRectangle(
                        &D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: sidebar_w,
                            bottom: height,
                        },
                        &sb_brush,
                    );

                    // Brand header + Temp + New Tab buttons.
                    let brand: Vec<u16> = "Vela".encode_utf16().collect();
                    rt.DrawText(
                        &brand,
                        &self.title_format,
                        &D2D_RECT_F {
                            left: 14.0,
                            top: 0.0,
                            right: sidebar_w - 76.0,
                            bottom: toolbar_h,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    let temp_sym: Vec<u16> = "🔒".encode_utf16().collect();
                    rt.DrawText(
                        &temp_sym,
                        &self.small_format,
                        &D2D_RECT_F {
                            left: sidebar_w - 62.0,
                            top: 0.0,
                            right: sidebar_w - 34.0,
                            bottom: toolbar_h,
                        },
                        &mut_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    let plus: Vec<u16> = "+".encode_utf16().collect();
                    rt.DrawText(
                        &plus,
                        &self.title_format,
                        &D2D_RECT_F {
                            left: sidebar_w - 30.0,
                            top: 0.0,
                            right: sidebar_w - 8.0,
                            bottom: toolbar_h,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );

                    // Workspace pills strip.
                    let ws_count = self.state.workspaces.len().max(1);
                    let add_w = scale_dip(26, dpi) as f32;
                    let avail = (sidebar_w - add_w - 14.0).max(1.0);
                    let pill_w = avail / ws_count as f32;
                    for (i, ws) in self.state.workspaces.iter().enumerate() {
                        let left = 8.0 + i as f32 * pill_w;
                        let pill = D2D_RECT_F {
                            left: left + 1.0,
                            top: toolbar_h + 3.0,
                            right: left + pill_w - 2.0,
                            bottom: toolbar_h + ws_h - 3.0,
                        };
                        let active = ws.id == self.state.active_workspace_id;
                        if active {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: pill,
                                    radiusX: 5.0,
                                    radiusY: 5.0,
                                },
                                &act_brush,
                            );
                        }
                        let label: Vec<u16> = ws.name.encode_utf16().collect();
                        rt.DrawText(
                            &label,
                            &self.small_format,
                            &D2D_RECT_F {
                                left: pill.left + 6.0,
                                top: pill.top,
                                right: pill.right - 4.0,
                                bottom: pill.bottom,
                            },
                            if active { &txt_brush } else { &mut_brush },
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    let ws_plus: Vec<u16> = "+".encode_utf16().collect();
                    rt.DrawText(
                        &ws_plus,
                        &self.text_format,
                        &D2D_RECT_F {
                            left: sidebar_w - add_w - 2.0,
                            top: toolbar_h,
                            right: sidebar_w - 4.0,
                            bottom: toolbar_h + ws_h,
                        },
                        &mut_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );

                    // Hierarchical tab sections.
                    let visible = self.state.visible_tabs_for_active_workspace();
                    let mut cursor_y = toolbar_h + ws_h + 4.0;
                    let mut last_section = 0u8;
                    for tab in visible {
                        let (section, section_title) = if tab.is_essential {
                            (1, "ESSENTIALS")
                        } else if tab.pinned {
                            (2, "PINNED")
                        } else {
                            (3, "TABS")
                        };
                        if section != last_section {
                            let hdr: Vec<u16> = section_title.encode_utf16().collect();
                            rt.DrawText(
                                &hdr,
                                &self.small_format,
                                &D2D_RECT_F {
                                    left: 14.0,
                                    top: cursor_y,
                                    right: sidebar_w - 10.0,
                                    bottom: cursor_y + header_h,
                                },
                                &mut_brush,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                            cursor_y += header_h;
                            last_section = section;
                        }

                        let row = D2D_RECT_F {
                            left: 8.0,
                            top: cursor_y,
                            right: sidebar_w - 8.0,
                            bottom: cursor_y + tab_h,
                        };
                        let is_active = self.state.active_tab_id == Some(tab.id);
                        if is_active {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: row,
                                    radiusX: 6.0,
                                    radiusY: 6.0,
                                },
                                &act_brush,
                            );
                        }
                        let prefix = if tab.is_ephemeral {
                            "🔒 "
                        } else if matches!(
                            tab.state,
                            TabLifecycleState::Cold | TabLifecycleState::Discarded
                        ) {
                            "💤 "
                        } else {
                            ""
                        };
                        let display = format!("{prefix}{}", tab.title);
                        let title: Vec<u16> = display.encode_utf16().collect();
                        let fg = if is_active { &txt_brush } else { &mut_brush };
                        rt.DrawText(
                            &title,
                            &self.text_format,
                            &D2D_RECT_F {
                                left: row.left + 10.0,
                                top: row.top,
                                right: row.right - 24.0,
                                bottom: row.bottom,
                            },
                            fg,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                        let close_sym: Vec<u16> = "×".encode_utf16().collect();
                        rt.DrawText(
                            &close_sym,
                            &self.text_format,
                            &D2D_RECT_F {
                                left: row.right - 18.0,
                                top: row.top,
                                right: row.right - 4.0,
                                bottom: row.bottom,
                            },
                            &mut_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                        cursor_y += tab_h + 2.0;
                    }

                    // Optional auto-update pill above Settings button.
                    let settings_h = scale_dip(SETTINGS_BTN_HEIGHT_DIP, dpi) as f32;
                    let settings_top = height - settings_h - 8.0;
                    if let UpdateUiState::Available(info) = &self.update_state {
                        let banner_h = scale_dip(UPDATE_BANNER_HEIGHT_DIP, dpi) as f32;
                        let pill = D2D_RECT_F {
                            left: 8.0,
                            top: settings_top - banner_h - 6.0,
                            right: sidebar_w - 8.0,
                            bottom: settings_top - 6.0,
                        };
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: pill,
                                radiusX: 6.0,
                                radiusY: 6.0,
                            },
                            &act_brush,
                        );
                        let label = format!("Update to v{} ↻", info.version);
                        let text: Vec<u16> = label.encode_utf16().collect();
                        rt.DrawText(
                            &text,
                            &self.small_format,
                            &D2D_RECT_F {
                                left: pill.left + 10.0,
                                top: pill.top,
                                right: pill.right - 8.0,
                                bottom: pill.bottom,
                            },
                            &txt_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }

                    // Settings button at bottom of sidebar.
                    let settings_rect = D2D_RECT_F {
                        left: 8.0,
                        top: settings_top,
                        right: sidebar_w - 8.0,
                        bottom: height - 8.0,
                    };
                    if self.settings_open {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: settings_rect,
                                radiusX: 6.0,
                                radiusY: 6.0,
                            },
                            &act_brush,
                        );
                    }
                    let settings_lbl: Vec<u16> = "⚙ Settings".encode_utf16().collect();
                    rt.DrawText(
                        &settings_lbl,
                        &self.text_format,
                        &D2D_RECT_F {
                            left: settings_rect.left + 10.0,
                            top: settings_rect.top,
                            right: settings_rect.right - 8.0,
                            bottom: settings_rect.bottom,
                        },
                        if self.settings_open {
                            &txt_brush
                        } else {
                            &mut_brush
                        },
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );

                    // Sidebar divider.
                    rt.DrawLine(
                        Vector2 {
                            X: sidebar_w - 0.5,
                            Y: 0.0,
                        },
                        Vector2 {
                            X: sidebar_w - 0.5,
                            Y: height,
                        },
                        &brd_brush,
                        1.0,
                        None,
                    );
                }

                // Top toolbar divider.
                rt.DrawLine(
                    Vector2 {
                        X: sidebar_w,
                        Y: toolbar_h - 0.5,
                    },
                    Vector2 {
                        X: width,
                        Y: toolbar_h - 0.5,
                    },
                    &brd_brush,
                    1.0,
                    None,
                );

                // Nav glyphs (sidebar toggle, back, forward, reload).
                let nav_items = ["☰", "←", "→", "↻"];
                let nav_btn_w = scale_dip(32, dpi) as f32;
                for (i, label) in nav_items.iter().enumerate() {
                    let g: Vec<u16> = label.encode_utf16().collect();
                    let left = sidebar_w + 6.0 + (i as f32) * nav_btn_w;
                    rt.DrawText(
                        &g,
                        &self.text_format,
                        &D2D_RECT_F {
                            left: left + 8.0,
                            top: 0.0,
                            right: left + nav_btn_w,
                            bottom: toolbar_h,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                // Window caption buttons (min, max, close).
                let captions = ["—", "□", "×"];
                for (i, sym) in captions.iter().enumerate() {
                    let g: Vec<u16> = sym.encode_utf16().collect();
                    let left = width - btn_w * (3 - i) as f32;
                    rt.DrawText(
                        &g,
                        &self.text_format,
                        &D2D_RECT_F {
                            left: left + btn_w * 0.35,
                            top: 0.0,
                            right: left + btn_w,
                            bottom: toolbar_h,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                // Native Settings view overlaid in the viewport area when open.
                if self.settings_open {
                    let left = sidebar_w + 36.0;
                    let top = toolbar_h + 28.0;
                    let panel_w = (width - sidebar_w - 72.0).max(280.0);

                    let hdr: Vec<u16> = format!("Settings — Vela v{}", env!("CARGO_PKG_VERSION"))
                        .encode_utf16()
                        .collect();
                    rt.DrawText(
                        &hdr,
                        &self.title_format,
                        &D2D_RECT_F {
                            left,
                            top,
                            right: left + panel_w - 40.0,
                            bottom: top + 30.0,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    let close_lbl: Vec<u16> = "×".encode_utf16().collect();
                    rt.DrawText(
                        &close_lbl,
                        &self.title_format,
                        &D2D_RECT_F {
                            left: left + panel_w - 30.0,
                            top,
                            right: left + panel_w,
                            bottom: top + 30.0,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );

                    let sec_lbl: Vec<u16> = "UPDATES".encode_utf16().collect();
                    rt.DrawText(
                        &sec_lbl,
                        &self.small_format,
                        &D2D_RECT_F {
                            left,
                            top: top + 46.0,
                            right: left + panel_w,
                            bottom: top + 66.0,
                        },
                        &mut_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );

                    let disabled_reason = std::env::current_exe()
                        .ok()
                        .and_then(|p| updater::self_update_disabled_reason(&p));

                    let status_text = match &self.update_state {
                        UpdateUiState::Idle => {
                            if let Some(reason) = disabled_reason {
                                format!(
                                    "Current version: v{} · Self-update disabled ({reason})",
                                    env!("CARGO_PKG_VERSION")
                                )
                            } else {
                                format!("Current version: v{}", env!("CARGO_PKG_VERSION"))
                            }
                        }
                        UpdateUiState::Checking => "Checking for updates…".to_string(),
                        UpdateUiState::UpToDate { latest } => {
                            format!("Up to date (v{latest})")
                        }
                        UpdateUiState::Available(info) => {
                            format!("New version available: v{}", info.version)
                        }
                        UpdateUiState::Downloading { version } => {
                            format!("Downloading & verifying v{version}…")
                        }
                        UpdateUiState::Error(err) => format!("Error: {err}"),
                        UpdateUiState::ReadyToRestart => "Restarting to apply update…".to_string(),
                    };
                    let st_w: Vec<u16> = status_text.encode_utf16().collect();
                    rt.DrawText(
                        &st_w,
                        &self.text_format,
                        &D2D_RECT_F {
                            left,
                            top: top + 70.0,
                            right: left + panel_w,
                            bottom: top + 96.0,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );

                    let toggle_label: Vec<u16> =
                        "Check for updates on startup".encode_utf16().collect();
                    rt.DrawText(
                        &toggle_label,
                        &self.text_format,
                        &D2D_RECT_F {
                            left,
                            top: top + 108.0,
                            right: left + 260.0,
                            bottom: top + 136.0,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    let pill_rect = D2D_RECT_F {
                        left: left + 270.0,
                        top: top + 110.0,
                        right: left + 332.0,
                        bottom: top + 134.0,
                    };
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: pill_rect,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        },
                        &act_brush,
                    );
                    let toggle_state: Vec<u16> = if self.auto_check_updates { "ON" } else { "OFF" }
                        .encode_utf16()
                        .collect();
                    rt.DrawText(
                        &toggle_state,
                        &self.small_format,
                        &D2D_RECT_F {
                            left: pill_rect.left + 16.0,
                            top: pill_rect.top,
                            right: pill_rect.right,
                            bottom: pill_rect.bottom,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );

                    let btn_y = top + 154.0;
                    let btn_h = 34.0;
                    let mut bx = left;

                    let check_rect = D2D_RECT_F {
                        left: bx,
                        top: btn_y,
                        right: bx + 154.0,
                        bottom: btn_y + btn_h,
                    };
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: check_rect,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        },
                        &act_brush,
                    );
                    let check_lbl: Vec<u16> = "Check for updates".encode_utf16().collect();
                    rt.DrawText(
                        &check_lbl,
                        &self.text_format,
                        &D2D_RECT_F {
                            left: check_rect.left + 14.0,
                            top: check_rect.top,
                            right: check_rect.right - 6.0,
                            bottom: check_rect.bottom,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    bx += 166.0;

                    if disabled_reason.is_none()
                        && matches!(self.update_state, UpdateUiState::Available(_))
                    {
                        let upd_rect = D2D_RECT_F {
                            left: bx,
                            top: btn_y,
                            right: bx + 120.0,
                            bottom: btn_y + btn_h,
                        };
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: upd_rect,
                                radiusX: 6.0,
                                radiusY: 6.0,
                            },
                            &act_brush,
                        );
                        let upd_lbl: Vec<u16> = "Update now".encode_utf16().collect();
                        rt.DrawText(
                            &upd_lbl,
                            &self.text_format,
                            &D2D_RECT_F {
                                left: upd_rect.left + 16.0,
                                top: upd_rect.top,
                                right: upd_rect.right - 6.0,
                                bottom: upd_rect.bottom,
                            },
                            &txt_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                        bx += 132.0;
                    }

                    let gh_rect = D2D_RECT_F {
                        left: bx,
                        top: btn_y,
                        right: bx + 136.0,
                        bottom: btn_y + btn_h,
                    };
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: gh_rect,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        },
                        &act_brush,
                    );
                    let gh_lbl: Vec<u16> = "View on GitHub".encode_utf16().collect();
                    rt.DrawText(
                        &gh_lbl,
                        &self.text_format,
                        &D2D_RECT_F {
                            left: gh_rect.left + 14.0,
                            top: gh_rect.top,
                            right: gh_rect.right - 6.0,
                            bottom: gh_rect.bottom,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );

                    // About section with website and Buy Me a Coffee links.
                    let about_top = top + 210.0;
                    let about_hdr: Vec<u16> = "ABOUT".encode_utf16().collect();
                    rt.DrawText(
                        &about_hdr,
                        &self.small_format,
                        &D2D_RECT_F {
                            left,
                            top: about_top,
                            right: left + panel_w,
                            bottom: about_top + 20.0,
                        },
                        &mut_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    let about_txt: Vec<u16> = format!(
                        "Vela Browser · MIT License · {} · {}",
                        updater::WEBSITE_URL,
                        updater::BUY_ME_A_COFFEE_URL
                    )
                    .encode_utf16()
                    .collect();
                    rt.DrawText(
                        &about_txt,
                        &self.text_format,
                        &D2D_RECT_F {
                            left,
                            top: about_top + 24.0,
                            right: left + panel_w,
                            bottom: about_top + 48.0,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );

                    let link_y = about_top + 56.0;
                    let web_rect = D2D_RECT_F {
                        left,
                        top: link_y,
                        right: left + 124.0,
                        bottom: link_y + btn_h,
                    };
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: web_rect,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        },
                        &act_brush,
                    );
                    let web_lbl: Vec<u16> = "pablors.net".encode_utf16().collect();
                    rt.DrawText(
                        &web_lbl,
                        &self.text_format,
                        &D2D_RECT_F {
                            left: web_rect.left + 16.0,
                            top: web_rect.top,
                            right: web_rect.right - 6.0,
                            bottom: web_rect.bottom,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );

                    let bmc_rect = D2D_RECT_F {
                        left: left + 136.0,
                        top: link_y,
                        right: left + 296.0,
                        bottom: link_y + btn_h,
                    };
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: bmc_rect,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        },
                        &act_brush,
                    );
                    let bmc_lbl: Vec<u16> = "Buy Me a Coffee".encode_utf16().collect();
                    rt.DrawText(
                        &bmc_lbl,
                        &self.text_format,
                        &D2D_RECT_F {
                            left: bmc_rect.left + 18.0,
                            top: bmc_rect.top,
                            right: bmc_rect.right - 6.0,
                            bottom: bmc_rect.bottom,
                        },
                        &txt_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            if rt.EndDraw(None, None).is_err() {
                self.render_target = None;
            }
            let _ = EndPaint(self.hwnd, &ps);
        }

        if self.cloaked {
            self.cloaked = false;
            set_window_cloaked(self.hwnd, false);
        }
    }

    fn handle_left_click(&mut self, x: i32, y: i32) {
        let dpi = self.dpi();
        let rc = self.client_rect();
        let sidebar_w = self.sidebar_width_px();
        let toolbar_h = scale_dip(TOOLBAR_HEIGHT_DIP, dpi);
        let btn_w = scale_dip(CAPTION_BTN_WIDTH_DIP, dpi);

        if y < toolbar_h {
            if x >= rc.right - btn_w {
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
                return;
            }
            if x >= rc.right - btn_w * 2 {
                unsafe {
                    if IsZoomed(self.hwnd).as_bool() {
                        let _ = ShowWindow(self.hwnd, SW_RESTORE);
                    } else {
                        let _ = ShowWindow(self.hwnd, SW_MAXIMIZE);
                    }
                }
                return;
            }
            if x >= rc.right - btn_w * 3 {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
                }
                return;
            }
            if !self.sidebar_collapsed {
                if x >= sidebar_w - 34 && x < sidebar_w {
                    self.open_new_tab(None, false);
                    return;
                }
                if x >= sidebar_w - 64 && x < sidebar_w - 34 {
                    self.open_new_tab(None, true);
                    return;
                }
            }
            let nav_btn_w = scale_dip(32, dpi);
            let nav_start = sidebar_w + 6;
            if x >= nav_start && x < nav_start + nav_btn_w * 4 {
                let idx = (x - nav_start) / nav_btn_w;
                if idx == 0 {
                    self.toggle_sidebar();
                    return;
                }
                if let Some(id) = self.state.active_tab_id
                    && let Some(tab) = self.engine.borrow().tab(id)
                {
                    match idx {
                        1 => tab.go_back(),
                        2 => tab.go_forward(),
                        3 => tab.reload(),
                        _ => {}
                    }
                }
                return;
            }
        }

        if self.settings_open && x >= sidebar_w && y >= toolbar_h {
            self.handle_settings_click(x, y);
            return;
        }

        if let Some(hit) = self.hit_test_sidebar(x, y) {
            match hit {
                SidebarHit::Workspace(ws_id) => {
                    self.switch_workspace_by_id(ws_id);
                }
                SidebarHit::NewWorkspace => self.create_and_switch_workspace(),
                SidebarHit::UpdateBanner => self.set_settings_open(true),
                SidebarHit::SettingsButton => self.set_settings_open(!self.settings_open),
                SidebarHit::Tab(id, close_clicked) => {
                    if close_clicked {
                        self.close_tab(id);
                    } else {
                        self.set_settings_open(false);
                        self.select_tab(id);
                    }
                }
            }
        }
    }

    fn set_settings_open(&mut self, open: bool) {
        if self.settings_open == open {
            return;
        }
        self.settings_open = open;
        if let Some(active_id) = self.state.active_tab_id
            && let Some(tab) = self.engine.borrow().tab(active_id)
        {
            tab.set_visible(!open);
        }
        self.invalidate();
    }

    fn handle_settings_click(&mut self, x: i32, y: i32) {
        let dpi = self.dpi();
        let rc = self.client_rect();
        let sidebar_w = self.sidebar_width_px() as f32;
        let toolbar_h = scale_dip(TOOLBAR_HEIGHT_DIP, dpi) as f32;
        let width = rc.right as f32;
        let left = sidebar_w + 36.0;
        let top = toolbar_h + 28.0;
        let panel_w = (width - sidebar_w - 72.0).max(280.0);
        let xf = x as f32;
        let yf = y as f32;

        if xf >= left + panel_w - 34.0
            && xf <= left + panel_w + 4.0
            && yf >= top
            && yf <= top + 32.0
        {
            self.set_settings_open(false);
            return;
        }

        if xf >= left + 270.0 && xf <= left + 332.0 && yf >= top + 108.0 && yf <= top + 136.0 {
            self.auto_check_updates = !self.auto_check_updates;
            self.save_session();
            self.invalidate();
            return;
        }

        let disabled_reason = std::env::current_exe()
            .ok()
            .and_then(|p| updater::self_update_disabled_reason(&p));

        let btn_y = top + 154.0;
        let btn_h = 34.0;
        let link_y = top + 266.0;
        if yf >= link_y && yf <= link_y + btn_h {
            if xf >= left && xf <= left + 124.0 {
                self.set_settings_open(false);
                if let Ok(parsed) = Url::parse(updater::WEBSITE_URL) {
                    self.open_new_tab(Some(parsed), false);
                }
                return;
            }
            if xf >= left + 136.0 && xf <= left + 296.0 {
                self.set_settings_open(false);
                if let Ok(parsed) = Url::parse(updater::BUY_ME_A_COFFEE_URL) {
                    self.open_new_tab(Some(parsed), false);
                }
                return;
            }
        }
        if yf < btn_y || yf > btn_y + btn_h {
            return;
        }
        let mut bx = left;

        if xf >= bx && xf <= bx + 154.0 {
            if !matches!(
                self.update_state,
                UpdateUiState::Checking | UpdateUiState::Downloading { .. }
            ) {
                self.update_state = UpdateUiState::Checking;
                spawn_update_check(self.hwnd.0 as isize, Arc::clone(&self.shared_update_state));
                self.invalidate();
            }
            return;
        }
        bx += 166.0;

        if disabled_reason.is_none()
            && let UpdateUiState::Available(info) = self.update_state.clone()
        {
            if xf >= bx && xf <= bx + 120.0 {
                spawn_update_apply(
                    self.hwnd.0 as isize,
                    Arc::clone(&self.shared_update_state),
                    info,
                );
                return;
            }
            bx += 132.0;
        }

        if xf >= bx && xf <= bx + 136.0 {
            let target_url = match &self.update_state {
                UpdateUiState::Available(info) => info.html_url.clone(),
                _ => updater::GITHUB_RELEASES_URL.to_string(),
            };
            self.set_settings_open(false);
            if let Ok(parsed) = Url::parse(&target_url) {
                self.open_new_tab(Some(parsed), false);
            }
        }
    }
    fn is_toolbar_interactive_x(&self, x: i32) -> bool {
        let dpi = self.dpi();
        let rc = self.client_rect();
        let sidebar_w = self.sidebar_width_px();
        let btn_w = scale_dip(CAPTION_BTN_WIDTH_DIP, dpi);
        let nav_btn_w = scale_dip(32, dpi);
        let nav_start = sidebar_w + 6;

        // Minimize button (maximize is handled via HTMAXBUTTON for Snap Layouts).
        if x >= rc.right - btn_w * 3 && x < rc.right - btn_w * 2 {
            return true;
        }
        // Close button.
        if x >= rc.right - btn_w {
            return true;
        }
        // Sidebar quick-action buttons (ephemeral + new tab).
        if !self.sidebar_collapsed && x >= sidebar_w - 64 && x < sidebar_w {
            return true;
        }
        // Toolbar navigation buttons (sidebar toggle, back, forward, reload).
        x >= nav_start && x < nav_start + nav_btn_w * 4
    }
}

/// Launches the Vela Browser main window and runs the Win32 message loop.
pub fn run_window() -> Result<(), String> {
    let dark_mode = is_system_dark_mode();
    let instance = unsafe { GetModuleHandleW(None) }.map_err(|e| e.to_string())?;
    let class_name = w!("VelaMainWindow");

    let wc = WNDCLASSW {
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        hInstance: instance.into(),
        lpszClassName: class_name,
        lpfnWndProc: Some(wnd_proc),
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("Vela"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1280,
            820,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
    .map_err(|e| e.to_string())?;

    set_window_cloaked(hwnd, true);
    apply_dark_mode(hwnd, dark_mode);
    apply_mica_alt(hwnd);
    apply_rounded_corners(hwnd);
    extend_frame_for_custom_titlebar(hwnd);

    let url_edit = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_CLIPSIBLINGS.0 | ES_AUTOHSCROLL as u32),
            0,
            0,
            200,
            24,
            Some(hwnd),
            None,
            Some(instance.into()),
            None,
        )
    }
    .map_err(|e| e.to_string())?;

    unsafe {
        let _ = SetWindowSubclass(url_edit, Some(url_edit_proc), 1, hwnd.0 as usize);
    }

    let edit_bg = if dark_mode {
        COLORREF(0x002B2B2B)
    } else {
        COLORREF(0x00FFFFFF)
    };
    let edit_brush = unsafe { CreateSolidBrush(edit_bg) };

    let d2d_factory: ID2D1Factory =
        unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
            .map_err(|e| e.to_string())?;
    let dwrite_factory: IDWriteFactory =
        unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.map_err(|e| e.to_string())?;

    let font_name = w!("Segoe UI Variable");
    let text_format = unsafe {
        dwrite_factory.CreateTextFormat(
            font_name,
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            13.0,
            w!("en-us"),
        )
    }
    .map_err(|e| e.to_string())?;
    unsafe {
        let _ = text_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = text_format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    }

    let small_format = unsafe {
        dwrite_factory.CreateTextFormat(
            font_name,
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            10.5,
            w!("en-us"),
        )
    }
    .map_err(|e| e.to_string())?;
    unsafe {
        let _ = small_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = small_format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    }

    let title_format = unsafe {
        dwrite_factory.CreateTextFormat(
            font_name,
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            15.0,
            w!("en-us"),
        )
    }
    .map_err(|e| e.to_string())?;
    unsafe {
        let _ = title_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = title_format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    }

    let session_path = default_session_path();
    let (state, search_engine, auto_check_updates) = load_session(&session_path)
        .unwrap_or_else(|| (BrowserState::new(), SearchEngine::default(), true));

    let engine = Rc::new(RefCell::new(WebView2Host::new(hwnd)));
    let shared_update_state = Arc::new(Mutex::new(None));
    let app = Box::new(WindowApp {
        hwnd,
        url_edit,
        edit_brush,
        dark_mode,
        sidebar_collapsed: false,
        search_engine,
        session_path,
        hibernation_cfg: HibernationConfig::default(),
        state,
        engine: Rc::clone(&engine),
        d2d_factory,
        render_target: None,
        text_format,
        small_format,
        title_format,
        cloaked: true,
        auto_check_updates,
        settings_open: false,
        update_state: UpdateUiState::Idle,
        shared_update_state: Arc::clone(&shared_update_state),
    });

    unsafe {
        SetWindowLongPtrW(
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
            Box::into_raw(app) as isize,
        );
        let _ = SetTimer(
            Some(hwnd),
            HIBERNATION_TIMER_ID,
            HIBERNATION_INTERVAL_MS,
            None,
        );
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }

    let disabled_reason = std::env::current_exe()
        .ok()
        .and_then(|p| updater::self_update_disabled_reason(&p));
    if auto_check_updates
        && disabled_reason.is_none()
        && std::env::var_os("VELA_NO_UPDATE_CHECK").is_none()
    {
        spawn_update_check(hwnd.0 as isize, shared_update_state);
    }

    if let Err(err) = WebView2Host::init_environment(engine) {
        tracing::error!("Failed to initialize WebView2 environment: {err}");
    }

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
        updater::confirm_update_started();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let ptr = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
            as *mut WindowApp;
        if !ptr.is_null() {
            drop(Box::from_raw(ptr));
        }
    }

    Ok(())
}

unsafe extern "system" fn url_edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    ref_data: usize,
) -> LRESULT {
    catch_ffi_panic(LRESULT(0), || match msg {
        WM_KEYDOWN if wparam.0 as u16 == VK_RETURN.0 => {
            let parent = HWND(ref_data as *mut core::ffi::c_void);
            unsafe {
                let _ = PostMessageW(Some(parent), WM_VELA_URL_SUBMIT, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_CHAR if wparam.0 == 0x0D || wparam.0 == 0x0A => LRESULT(0),
        _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
    })
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    catch_ffi_panic(unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }, || {
        if msg == WM_NCCALCSIZE {
            if let Some(res) = unsafe { handle_nccalcsize(hwnd, wparam, lparam) } {
                return res;
            }
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }

        let ptr = unsafe {
            GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowApp
        };
        if ptr.is_null() {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        let app = unsafe { &mut *ptr };

        match msg {
            WM_NCHITTEST => {
                let dpi = app.dpi();
                let caption_h = scale_dip(TOOLBAR_HEIGHT_DIP, dpi);
                let max_btn = app.max_button_rect();
                unsafe {
                    handle_nchittest(hwnd, wparam, lparam, max_btn, caption_h, |x| {
                        app.is_toolbar_interactive_x(x)
                    })
                }
            }
            WM_NCLBUTTONDOWN if wparam.0 as u32 == HTMAXBUTTON => LRESULT(0),
            WM_NCLBUTTONUP if wparam.0 as u32 == HTMAXBUTTON => {
                unsafe {
                    if IsZoomed(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    } else {
                        let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                    }
                }
                LRESULT(0)
            }
            WM_SIZE => {
                if let Some(rt) = &app.render_target {
                    let rc = app.client_rect();
                    let size = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
                        width: (rc.right - rc.left).max(1) as u32,
                        height: (rc.bottom - rc.top).max(1) as u32,
                    };
                    let _ = unsafe { rt.Resize(&size) };
                }
                app.layout_controls();
                app.invalidate();
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let suggested = unsafe { &*(lparam.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                app.layout_controls();
                app.invalidate();
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                unsafe {
                    if app.dark_mode {
                        SetTextColor(hdc, COLORREF(0x00F3F3F3));
                        SetBkColor(hdc, COLORREF(0x002B2B2B));
                    } else {
                        SetTextColor(hdc, COLORREF(0x001B1B1B));
                        SetBkColor(hdc, COLORREF(0x00FFFFFF));
                    }
                }
                LRESULT(app.edit_brush.0 as isize)
            }
            WM_PAINT => {
                app.paint();
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                app.handle_left_click(x, y);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                if let Some(SidebarHit::Tab(id, _)) = app.hit_test_sidebar(x, y) {
                    app.show_tab_context_menu(id, x, y);
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == HIBERNATION_TIMER_ID => {
                app.run_hibernation_tick();
                LRESULT(0)
            }
            WM_VELA_ENV_READY => {
                app.layout_controls();
                if let Some(active_id) = app.state.active_tab_id {
                    app.materialize_tab(active_id);
                    app.sync_url_bar();
                    app.invalidate();
                } else {
                    app.open_new_tab(None, false);
                }
                LRESULT(0)
            }
            WM_VELA_URL_SUBMIT => {
                app.navigate_from_url_bar();
                LRESULT(0)
            }
            WM_VELA_UPDATE_STATE => {
                if let Ok(mut guard) = app.shared_update_state.lock()
                    && let Some(next) = guard.take()
                {
                    let should_close = matches!(next, UpdateUiState::ReadyToRestart);
                    app.update_state = next;
                    app.invalidate();
                    if should_close {
                        unsafe {
                            let _ = DestroyWindow(app.hwnd);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_VELA_ACCEL_NEW_TAB => {
                app.open_new_tab(None, false);
                LRESULT(0)
            }
            WM_VELA_ACCEL_EPHEMERAL_TAB => {
                app.open_new_tab(None, true);
                LRESULT(0)
            }
            WM_VELA_ACCEL_TOGGLE_SIDEBAR => {
                app.toggle_sidebar();
                LRESULT(0)
            }
            WM_VELA_ACCEL_CLOSE_TAB => {
                if let Some(id) = app.state.active_tab_id {
                    app.close_tab(id);
                }
                LRESULT(0)
            }
            WM_VELA_ACCEL_FOCUS_URL => {
                unsafe {
                    let _ = SetFocus(Some(app.url_edit));
                    SendMessageW(
                        app.url_edit,
                        EM_SETSEL,
                        Some(WPARAM(0)),
                        Some(LPARAM(-1isize)),
                    );
                }
                LRESULT(0)
            }
            WM_VELA_ACCEL_NEXT_TAB => {
                if let Some(id) = app.state.select_next_tab() {
                    app.select_tab(id);
                }
                LRESULT(0)
            }
            WM_VELA_ACCEL_PREV_TAB => {
                if let Some(id) = app.state.select_prev_tab() {
                    app.select_tab(id);
                }
                LRESULT(0)
            }
            WM_VELA_ACCEL_RELOAD => {
                if let Some(id) = app.state.active_tab_id
                    && let Some(tab) = app.engine.borrow().tab(id)
                {
                    tab.reload();
                }
                LRESULT(0)
            }
            WM_VELA_ACCEL_BACK => {
                if let Some(id) = app.state.active_tab_id
                    && let Some(tab) = app.engine.borrow().tab(id)
                {
                    tab.go_back();
                }
                LRESULT(0)
            }
            WM_VELA_ACCEL_FORWARD => {
                if let Some(id) = app.state.active_tab_id
                    && let Some(tab) = app.engine.borrow().tab(id)
                {
                    tab.go_forward();
                }
                LRESULT(0)
            }
            WM_VELA_TAB_UPDATED => {
                let events = app.engine.borrow().drain_events();
                let mut should_save = false;
                for ev in events {
                    match ev {
                        TabCallbackEvent::TitleChanged { tab, title } => {
                            app.state
                                .apply_event(engine_api::EngineEvent::TitleChanged { tab, title });
                            should_save = true;
                        }
                        TabCallbackEvent::UrlChanged { tab, url } => {
                            if let Ok(parsed) = Url::parse(&url) {
                                app.state.apply_event(engine_api::EngineEvent::UrlChanged {
                                    tab,
                                    url: parsed,
                                });
                                if app.state.active_tab_id == Some(tab) {
                                    app.sync_url_bar();
                                }
                                should_save = true;
                            }
                        }
                        TabCallbackEvent::NewWindow { url } => {
                            if let Ok(parsed) = Url::parse(&url) {
                                app.open_new_tab(Some(parsed), false);
                            }
                        }
                    }
                }
                if should_save {
                    app.save_session();
                }
                app.invalidate();
                LRESULT(0)
            }
            WM_DESTROY => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), HIBERNATION_TIMER_ID);
                }
                app.save_session();
                unsafe {
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    })
}
