//! Windows 11 Microsoft Edge WebView2 Evergreen backend (`webview2-com`).
//!
//! Confines all COM types (`ICoreWebView2*`) inside this crate.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use engine_api::{EngineError, ProfileId, TabId, ViewportRect};
use platform_win::catch_ffi_panic;
use url::Url;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS, COREWEBVIEW2_COLOR,
    COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
    COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK, COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT,
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2_3, ICoreWebView2_8,
    ICoreWebView2_13, ICoreWebView2Controller, ICoreWebView2Controller2, ICoreWebView2Controller3,
    ICoreWebView2Environment, ICoreWebView2Environment10, ICoreWebView2EnvironmentOptions,
    ICoreWebView2EnvironmentOptions2, ICoreWebView2EnvironmentOptions3, ICoreWebView2Settings3,
    ICoreWebView2Settings9,
};
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, DocumentTitleChangedEventHandler,
    NewWindowRequestedEventHandler, SourceChangedEventHandler, TrySuspendCompletedHandler,
};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_B, VK_CONTROL, VK_E, VK_F5, VK_L, VK_LEFT, VK_MENU, VK_R, VK_RIGHT, VK_SHIFT,
    VK_T, VK_TAB, VK_W,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows_core::{HSTRING, Interface, PCWSTR, PWSTR};

/// Custom window messages posted asynchronously from WebView2 callbacks.
pub const WM_VELA_ACCEL_NEW_TAB: u32 = WM_APP + 1;
pub const WM_VELA_ACCEL_CLOSE_TAB: u32 = WM_APP + 2;
pub const WM_VELA_ACCEL_FOCUS_URL: u32 = WM_APP + 3;
pub const WM_VELA_ACCEL_NEXT_TAB: u32 = WM_APP + 4;
pub const WM_VELA_ACCEL_PREV_TAB: u32 = WM_APP + 5;
pub const WM_VELA_ACCEL_RELOAD: u32 = WM_APP + 6;
pub const WM_VELA_ACCEL_BACK: u32 = WM_APP + 7;
pub const WM_VELA_ACCEL_FORWARD: u32 = WM_APP + 8;
pub const WM_VELA_TAB_UPDATED: u32 = WM_APP + 9;
pub const WM_VELA_ENV_READY: u32 = WM_APP + 10;
pub const WM_VELA_ACCEL_EPHEMERAL_TAB: u32 = WM_APP + 11;
pub const WM_VELA_ACCEL_TOGGLE_SIDEBAR: u32 = WM_APP + 12;

/// Additional Chromium/Edge flags applied to the single hardened `CoreWebView2Environment`.
const HARDENED_BROWSER_ARGS: &str = concat!(
    "--disable-features=",
    "msSmartScreenProtection,",
    "msSingleSignOnOSForPrimaryAccountIsShared,",
    "msOneAuthWAM,",
    "msLazyLoadOneAuthInWebView,",
    "msLoadOneAuthInBackground,",
    "msForceOneAuthWAM ",
    "--force-webrtc-ip-handling-policy=default_public_interface_only"
);

/// Events delivered from WebView2 callbacks back to the UI thread.
#[derive(Debug, Clone)]
pub enum TabCallbackEvent {
    TitleChanged { tab: TabId, title: String },
    UrlChanged { tab: TabId, url: String },
    NewWindow { url: String },
}

/// Live WebView2 controller + view handle for a single tab.
pub struct WebView2Tab {
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
}

impl WebView2Tab {
    pub fn navigate(&self, url: &Url) -> Result<(), EngineError> {
        let wide = HSTRING::from(url.as_str());
        unsafe { self.webview.Navigate(PCWSTR(wide.as_ptr())) }
            .map_err(|e| EngineError::Backend(e.to_string()))
    }

    pub fn navigate_to_string(&self, html: &str) -> Result<(), EngineError> {
        let wide = HSTRING::from(html);
        unsafe { self.webview.NavigateToString(PCWSTR(wide.as_ptr())) }
            .map_err(|e| EngineError::Backend(e.to_string()))
    }

    pub fn go_back(&self) {
        unsafe {
            let _ = self.webview.GoBack();
        }
    }

    pub fn go_forward(&self) {
        unsafe {
            let _ = self.webview.GoForward();
        }
    }

    pub fn reload(&self) {
        unsafe {
            let _ = self.webview.Reload();
        }
    }

    pub fn set_visible(&self, visible: bool) {
        unsafe {
            let _ = self.controller.SetIsVisible(visible);
        }
    }

    pub fn set_bounds(&self, rect: ViewportRect) {
        let bounds = RECT {
            left: rect.x,
            top: rect.y,
            right: rect.x + rect.width.max(1),
            bottom: rect.y + rect.height.max(1),
        };
        unsafe {
            let _ = self.controller.SetBounds(bounds);
        }
    }

    pub fn close(&self) {
        unsafe {
            let _ = self.controller.Close();
        }
    }

    pub fn is_playing_audio(&self) -> bool {
        unsafe {
            if let Ok(wv8) = self.webview.cast::<ICoreWebView2_8>() {
                let mut playing = windows_core::BOOL::from(false);
                if wv8.IsDocumentPlayingAudio(&mut playing).is_ok() {
                    return playing.as_bool();
                }
            }
        }
        false
    }

    /// Level-1 hibernation: hides the controller first (COM precondition), then calls `TrySuspend`.
    pub fn try_suspend(&self) {
        unsafe {
            let _ = self.controller.SetIsVisible(false);
            if let Ok(wv3) = self.webview.cast::<ICoreWebView2_3>() {
                let handler = TrySuspendCompletedHandler::create(Box::new(move |res, ok| {
                    catch_ffi_panic(Ok(()), || {
                        tracing::debug!("TrySuspend completed: res={res:?} ok={ok}");
                        Ok(())
                    })
                }));
                let _ = wv3.TrySuspend(&handler);
            }
        }
    }

    /// Reverses Level-1 hibernation: resumes first, then shows the controller.
    pub fn resume(&self) {
        unsafe {
            if let Ok(wv3) = self.webview.cast::<ICoreWebView2_3>() {
                let _ = wv3.Resume();
            }
            let _ = self.controller.SetIsVisible(true);
        }
    }
}

/// Manages a single hardened `CoreWebView2Environment` and all live tab controllers.
pub struct WebView2Host {
    hwnd: HWND,
    env: Option<ICoreWebView2Environment>,
    tabs: HashMap<TabId, WebView2Tab>,
    pending_events: Rc<RefCell<Vec<TabCallbackEvent>>>,
}

impl WebView2Host {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            env: None,
            tabs: HashMap::new(),
            pending_events: Rc::new(RefCell::new(Vec::new())),
        }
    }

    pub fn is_ready(&self) -> bool {
        self.env.is_some()
    }

    /// Drains any pending tab events queued by WebView2 callbacks.
    pub fn drain_events(&self) -> Vec<TabCallbackEvent> {
        std::mem::take(&mut *self.pending_events.borrow_mut())
    }

    /// Initializes the single hardened `CoreWebView2Environment` asynchronously.
    /// Posts `WM_VELA_ENV_READY` to `self.hwnd` when complete.
    pub fn init_environment(host: Rc<RefCell<Self>>) -> Result<(), EngineError> {
        let hwnd = host.borrow().hwnd;
        let user_data_folder = default_user_data_folder();
        let _ = std::fs::create_dir_all(&user_data_folder);
        let udf_wide = HSTRING::from(user_data_folder.to_string_lossy().as_ref());

        let options = webview2_com::CoreWebView2EnvironmentOptions::default();
        unsafe {
            let opts: ICoreWebView2EnvironmentOptions = options.into();
            let args = HSTRING::from(HARDENED_BROWSER_ARGS);
            let _ = opts.SetAdditionalBrowserArguments(PCWSTR(args.as_ptr()));
            let _ = opts.SetAllowSingleSignOnUsingOSPrimaryAccount(false);
            if let Ok(opts2) = opts.cast::<ICoreWebView2EnvironmentOptions2>() {
                let _ = opts2.SetExclusiveUserDataFolderAccess(true);
            }

            if let Ok(opts3) = opts.cast::<ICoreWebView2EnvironmentOptions3>() {
                let _ = opts3.SetIsCustomCrashReportingEnabled(true);
            }

            let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
                move |result, env| {
                    catch_ffi_panic(Ok(()), || {
                        if result.is_ok() {
                            if let Some(env) = env {
                                host.borrow_mut().env = Some(env);
                                let _ = PostMessageW(
                                    Some(hwnd),
                                    WM_VELA_ENV_READY,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        } else {
                            tracing::error!("WebView2 environment creation failed: {result:?}");
                        }
                        Ok(())
                    })
                },
            ));

            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                PCWSTR(udf_wide.as_ptr()),
                &opts,
                &handler,
            )
            .map_err(|e| EngineError::Backend(e.to_string()))
        }
    }

    /// Creates a new WebView2 controller for `tab` inside the active environment.
    pub fn create_tab_view(
        host: Rc<RefCell<Self>>,
        tab: TabId,
        profile_id: ProfileId,
        is_ephemeral: bool,
        bounds: ViewportRect,
        dark_mode: bool,
        initial_url: Option<Url>,
        initial_html: Option<String>,
    ) -> Result<(), EngineError> {
        let (hwnd, env, events) = {
            let h = host.borrow();
            let env = h
                .env
                .clone()
                .ok_or_else(|| EngineError::Backend("environment not ready".to_string()))?;
            (h.hwnd, env, Rc::clone(&h.pending_events))
        };

        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                catch_ffi_panic(Ok(()), || unsafe {
                    if let Err(err) = result {
                        tracing::error!("WebView2 controller creation failed: {err}");
                        return Ok(());
                    }
                    let Some(controller) = controller else {
                        return Ok(());
                    };

                    if let Ok(ctrl2) = controller.cast::<ICoreWebView2Controller2>() {
                        let bg = if dark_mode {
                            COREWEBVIEW2_COLOR {
                                A: 255,
                                R: 32,
                                G: 32,
                                B: 32,
                            }
                        } else {
                            COREWEBVIEW2_COLOR {
                                A: 255,
                                R: 243,
                                G: 243,
                                B: 243,
                            }
                        };
                        let _ = ctrl2.SetDefaultBackgroundColor(bg);
                    }

                    if let Ok(ctrl3) = controller.cast::<ICoreWebView2Controller3>() {
                        let _ = ctrl3.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS);
                        let _ = ctrl3.SetShouldDetectMonitorScaleChanges(true);
                    }

                    let webview = controller.CoreWebView2()?;

                    if let Ok(settings) = webview.Settings() {
                        if let Ok(s9) = settings.cast::<ICoreWebView2Settings9>() {
                            let _ = s9.SetIsReputationCheckingRequired(false);
                        }
                        if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
                            let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
                        }
                    }

                    if let Ok(wv13) = webview.cast::<ICoreWebView2_13>()
                        && let Ok(wv_profile) = wv13.Profile()
                    {
                        let scheme = if dark_mode {
                            COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK
                        } else {
                            COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT
                        };
                        let _ = wv_profile.SetPreferredColorScheme(scheme);
                    }

                    // Wire AcceleratorKeyPressed asynchronously via PostMessageW.
                    let accel_hwnd = hwnd;
                    let mut token = 0i64;
                    let accel_handler = AcceleratorKeyPressedEventHandler::create(Box::new(
                        move |_sender, args| {
                            catch_ffi_panic(Ok(()), || {
                                let Some(args) = args else {
                                    return Ok(());
                                };
                                let mut kind = Default::default();
                                args.KeyEventKind(&mut kind)?;
                                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                                    && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                                {
                                    return Ok(());
                                }
                                let mut vk = 0u32;
                                args.VirtualKey(&mut vk)?;

                                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                                let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                                let alt = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;

                                let msg = if ctrl && shift && vk == VK_E.0 as u32 {
                                    Some(WM_VELA_ACCEL_EPHEMERAL_TAB)
                                } else if ctrl && vk == VK_B.0 as u32 {
                                    Some(WM_VELA_ACCEL_TOGGLE_SIDEBAR)
                                } else if ctrl && vk == VK_T.0 as u32 {
                                    Some(WM_VELA_ACCEL_NEW_TAB)
                                } else if ctrl && vk == VK_W.0 as u32 {
                                    Some(WM_VELA_ACCEL_CLOSE_TAB)
                                } else if ctrl && vk == VK_L.0 as u32 {
                                    Some(WM_VELA_ACCEL_FOCUS_URL)
                                } else if ctrl && vk == VK_TAB.0 as u32 {
                                    Some(if shift {
                                        WM_VELA_ACCEL_PREV_TAB
                                    } else {
                                        WM_VELA_ACCEL_NEXT_TAB
                                    })
                                } else if (ctrl && vk == VK_R.0 as u32) || vk == VK_F5.0 as u32 {
                                    Some(WM_VELA_ACCEL_RELOAD)
                                } else if alt && vk == VK_LEFT.0 as u32 {
                                    Some(WM_VELA_ACCEL_BACK)
                                } else if alt && vk == VK_RIGHT.0 as u32 {
                                    Some(WM_VELA_ACCEL_FORWARD)
                                } else {
                                    None
                                };

                                if let Some(msg) = msg {
                                    let _ = args.SetHandled(true);
                                    let _ =
                                        PostMessageW(Some(accel_hwnd), msg, WPARAM(0), LPARAM(0));
                                }
                                Ok(())
                            })
                        },
                    ));
                    let _ = controller.add_AcceleratorKeyPressed(&accel_handler, &mut token);

                    // Wire DocumentTitleChanged.
                    let title_events = Rc::clone(&events);
                    let title_hwnd = hwnd;
                    let title_handler =
                        DocumentTitleChangedEventHandler::create(Box::new(move |sender, _args| {
                            catch_ffi_panic(Ok(()), || {
                                if let Some(wv) = sender {
                                    let mut raw = PWSTR::null();
                                    if wv.DocumentTitle(&mut raw).is_ok() && !raw.is_null() {
                                        let title = raw.to_string().unwrap_or_default();
                                        windows::Win32::System::Com::CoTaskMemFree(Some(
                                            raw.0.cast(),
                                        ));
                                        title_events
                                            .borrow_mut()
                                            .push(TabCallbackEvent::TitleChanged { tab, title });
                                        let _ = PostMessageW(
                                            Some(title_hwnd),
                                            WM_VELA_TAB_UPDATED,
                                            WPARAM(0),
                                            LPARAM(0),
                                        );
                                    }
                                }
                                Ok(())
                            })
                        }));
                    let _ = webview.add_DocumentTitleChanged(&title_handler, &mut token);

                    // Wire SourceChanged.
                    let src_events = Rc::clone(&events);
                    let src_hwnd = hwnd;
                    let src_handler =
                        SourceChangedEventHandler::create(Box::new(move |sender, _args| {
                            catch_ffi_panic(Ok(()), || {
                                if let Some(wv) = sender {
                                    let mut raw = PWSTR::null();
                                    if wv.Source(&mut raw).is_ok() && !raw.is_null() {
                                        let url = raw.to_string().unwrap_or_default();
                                        windows::Win32::System::Com::CoTaskMemFree(Some(
                                            raw.0.cast(),
                                        ));
                                        src_events
                                            .borrow_mut()
                                            .push(TabCallbackEvent::UrlChanged { tab, url });
                                        let _ = PostMessageW(
                                            Some(src_hwnd),
                                            WM_VELA_TAB_UPDATED,
                                            WPARAM(0),
                                            LPARAM(0),
                                        );
                                    }
                                }
                                Ok(())
                            })
                        }));
                    let _ = webview.add_SourceChanged(&src_handler, &mut token);

                    // Wire NewWindowRequested to open links in a new Vela tab.
                    let nw_events = Rc::clone(&events);
                    let nw_hwnd = hwnd;
                    let nw_handler =
                        NewWindowRequestedEventHandler::create(Box::new(move |_sender, args| {
                            catch_ffi_panic(Ok(()), || {
                                if let Some(args) = args {
                                    let mut raw = PWSTR::null();
                                    if args.Uri(&mut raw).is_ok() && !raw.is_null() {
                                        let url = raw.to_string().unwrap_or_default();
                                        windows::Win32::System::Com::CoTaskMemFree(Some(
                                            raw.0.cast(),
                                        ));
                                        let _ = args.SetHandled(true);
                                        nw_events
                                            .borrow_mut()
                                            .push(TabCallbackEvent::NewWindow { url });
                                        let _ = PostMessageW(
                                            Some(nw_hwnd),
                                            WM_VELA_TAB_UPDATED,
                                            WPARAM(0),
                                            LPARAM(0),
                                        );
                                    }
                                }
                                Ok(())
                            })
                        }));
                    let _ = webview.add_NewWindowRequested(&nw_handler, &mut token);

                    let wv_tab = WebView2Tab {
                        controller,
                        webview,
                    };
                    wv_tab.set_bounds(bounds);
                    wv_tab.set_visible(true);

                    if let Some(html) = initial_html {
                        let _ = wv_tab.navigate_to_string(&html);
                    } else if let Some(url) = initial_url {
                        let _ = wv_tab.navigate(&url);
                    }

                    host.borrow_mut().tabs.insert(tab, wv_tab);
                    Ok(())
                })
            },
        ));

        unsafe {
            if let Ok(env10) = env.cast::<ICoreWebView2Environment10>()
                && let Ok(opts) = env10.CreateCoreWebView2ControllerOptions()
            {
                let pname = HSTRING::from(profile_id.as_internal_name());
                let _ = opts.SetProfileName(PCWSTR(pname.as_ptr()));
                if is_ephemeral {
                    let _ = opts.SetIsInPrivateModeEnabled(true);
                }
                return env10
                    .CreateCoreWebView2ControllerWithOptions(hwnd, &opts, &handler)
                    .map_err(|e| EngineError::Backend(e.to_string()));
            }
            env.CreateCoreWebView2Controller(hwnd, &handler)
                .map_err(|e| EngineError::Backend(e.to_string()))
        }
    }

    pub fn tab(&self, id: TabId) -> Option<&WebView2Tab> {
        self.tabs.get(&id)
    }

    pub fn has_live_view(&self, id: TabId) -> bool {
        self.tabs.contains_key(&id)
    }

    pub fn is_tab_playing_audio(&self, id: TabId) -> bool {
        self.tabs
            .get(&id)
            .is_some_and(WebView2Tab::is_playing_audio)
    }

    pub fn suspend_tab(&self, id: TabId) {
        if let Some(view) = self.tabs.get(&id) {
            view.try_suspend();
        }
    }

    pub fn resume_tab(&self, id: TabId, bounds: ViewportRect) {
        if let Some(view) = self.tabs.get(&id) {
            view.set_bounds(bounds);
            view.resume();
        }
    }

    pub fn show_only(&self, active: Option<TabId>, bounds: ViewportRect) {
        for (id, view) in &self.tabs {
            if Some(*id) == active {
                view.set_bounds(bounds);
                view.set_visible(true);
            } else {
                view.set_visible(false);
            }
        }
    }

    pub fn close_tab(&mut self, id: TabId) {
        if let Some(view) = self.tabs.remove(&id) {
            view.close();
        }
    }
}

fn default_user_data_folder() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Vela").join("WebView2")
    } else {
        std::env::temp_dir().join("Vela").join("WebView2")
    }
}
