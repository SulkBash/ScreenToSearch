use std::ptr;

use sts_core::models::{PointI, RawBgraImage};
use sts_core::settings::{AppSettings, ShortcutBinding};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM,
    LRESULT, POINT, WPARAM,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_INBOUND,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongPtrW, IsWindow, IsWindowVisible,
    KillTimer, LoadIconW, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, TrackPopupMenu,
    TranslateMessage, GWLP_USERDATA, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_YESNO,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, WM_DESTROY, WM_DISPLAYCHANGE, WM_INPUT, WM_LBUTTONDBLCLK, WM_NCCREATE,
    WM_NULL, WM_POWERBROADCAST, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::capture::capture_all_monitors;
use crate::history::{self, HistoryItem};
use crate::hooks::{self, WM_APP_HOLD_PRESSED, WM_APP_HOLD_RELEASED};
use crate::overlay::{
    self, PinCaptureRequest, WM_APP_OVERLAY_CLOSED, WM_APP_PIN_CAPTURE, WM_APP_SAVE_CAPTURE,
};
use crate::pin;
use crate::settings_ui::{
    self, WM_APP_CHECK_UPDATES, WM_APP_RECORDING_CHANGED, WM_APP_SETTINGS_UPDATED,
    WM_APP_TRY_CAPTURE,
};
use crate::updater::{self, ReleaseInfo, UpdateCheckResult};
use crate::win_util::{
    copy_bgra_to_clipboard, copy_text_to_clipboard, save_bgra_as_png_dialog,
    startup_refresh_if_enabled, to_wide, trim_working_set,
};
use crate::worker;

const HOST_CLASS: &str = "ScreenToSearchRustHost";
const SINGLETON_MUTEX: &str = "Local\\CircleToSearchForWindows.Singleton.5f238b73";
const SINGLETON_PIPE: &str = "\\\\.\\pipe\\CircleToSearchForWindows.Singleton.5f238b73";

const WM_APP_TRAY: u32 = 0x8000 + 1;
const WM_APP_SHOW_SETTINGS: u32 = 0x8000 + 50;
const WM_APP_UPDATE_CHECK_DONE: u32 = 0x8000 + 51;
const WM_APP_UPDATE_APPLY_DONE: u32 = 0x8000 + 52;

const HOLD_TIMER_ID: usize = 1;
const MENU_OPEN: u32 = 1001;
const MENU_SETTINGS: u32 = 1002;
const MENU_CLOSE_PINS: u32 = 1004;
const MENU_CHECK_UPDATES: u32 = 1005;
const MENU_EXIT: u32 = 1003;
const MENU_HIST_BASE: u32 = 3000;
const MENU_HIST_CLEAR: u32 = 3999;

struct HostState {
    hwnd: HWND,
    settings: AppSettings,
    settings_hwnd: HWND,
    overlays: Vec<HWND>,
    pins: Vec<HWND>,
    available_update: Option<ReleaseInfo>,
    update_busy: bool,
    restore_settings_after_surface: bool,
    recording: bool,
    opening: bool,
    tray_added: bool,
    taskbar_created_msg: u32,
}

impl HostState {
    fn new(settings: AppSettings) -> Self {
        let tb_w = to_wide("TaskbarCreated");
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(PCWSTR(tb_w.as_ptr())) };
        Self {
            hwnd: HWND::default(),
            settings,
            settings_hwnd: HWND::default(),
            overlays: Vec::new(),
            pins: Vec::new(),
            available_update: None,
            update_busy: false,
            restore_settings_after_surface: false,
            recording: false,
            opening: false,
            tray_added: false,
            taskbar_created_msg,
        }
    }

    fn start_update_check(&mut self, interactive: bool) {
        if self.update_busy {
            return;
        }
        self.update_busy = true;
        if interactive && !self.settings_hwnd.is_invalid() {
            settings_ui::set_update_label(self.settings_hwnd, "Checking…");
        }
        let host_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let res = updater::check_latest_release();
            let boxed = Box::new((interactive, res));
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(host_raw as *mut _)),
                    WM_APP_UPDATE_CHECK_DONE,
                    WPARAM(0),
                    LPARAM(Box::into_raw(boxed) as isize),
                );
            }
        });
    }

    fn prompt_and_apply_update(&mut self, info: ReleaseInfo) {
        let title = to_wide("Screen to Search — Update Available");
        let body = to_wide(&format!(
            "Screen to Search v{} is available (you have v{}).\n\nDownload, verify against SHA256SUMS.txt, and install now?",
            info.version,
            updater::CURRENT_VERSION
        ));
        let answer = unsafe { MessageBoxW(Some(self.hwnd), PCWSTR(body.as_ptr()), PCWSTR(title.as_ptr()), MB_YESNO | MB_ICONINFORMATION) };
        if answer != IDYES {
            return;
        }
        self.update_busy = true;
        if !self.settings_hwnd.is_invalid() {
            settings_ui::set_update_label(self.settings_hwnd, "Updating…");
        }
        let host_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let res = updater::download_and_apply_update(&info);
            let boxed = Box::new((info, res));
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(host_raw as *mut _)),
                    WM_APP_UPDATE_APPLY_DONE,
                    WPARAM(0),
                    LPARAM(Box::into_raw(boxed) as isize),
                );
            }
        });
    }

    fn prune_pins(&mut self) {
        self.pins.retain(|&h| !h.is_invalid() && unsafe { IsWindow(Some(h)).as_bool() });
    }

    fn close_all_pins(&mut self) {
        for h in self.pins.drain(..) {
            unsafe {
                if IsWindow(Some(h)).as_bool() {
                    let _ = DestroyWindow(h);
                }
            }
        }
    }

    fn add_tray_icon(&mut self) {
        let mut nid = NOTIFYICONDATAW::default();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        unsafe {
            let hmod = GetModuleHandleW(None).unwrap_or_default();
            nid.hIcon = LoadIconW(Some(hmod.into()), PCWSTR(1 as *const u16)).unwrap_or_default();
        }
        let tip = "Screen to Search";
        for (i, ch) in tip.encode_utf16().enumerate().take(nid.szTip.len() - 1) {
            nid.szTip[i] = ch;
        }
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                self.tray_added = true;
            }
        }
    }

    fn remove_tray_icon(&mut self) {
        if !self.tray_added {
            return;
        }
        let mut nid = NOTIFYICONDATAW::default();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = 1;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.tray_added = false;
    }

    fn show_settings(&mut self, welcome: bool) {
        if !self.overlays.is_empty() {
            self.close_surfaces();
        }
        if self.settings_hwnd.is_invalid() {
            self.settings_hwnd =
                settings_ui::create_settings_window(self.hwnd, self.settings.clone(), welcome);
        }
        if !self.settings_hwnd.is_invalid() {
            settings_ui::show_settings_window(self.settings_hwnd);
        }
    }

    fn show_tray_menu(&mut self) {
        self.prune_pins();
        let recent = history::snapshot();
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let open_w = to_wide("Open Screen to Search");
            let settings_w = to_wide("Settings");
            let exit_w = to_wide("Exit");
            let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN as usize, PCWSTR(open_w.as_ptr()));

            if self.settings.save_history {
                if let Ok(hist_menu) = CreatePopupMenu() {
                    if recent.is_empty() {
                        let empty_w = to_wide("(No recent captures)");
                        let _ = AppendMenuW(hist_menu, MF_STRING | MF_GRAYED, 0, PCWSTR(empty_w.as_ptr()));
                    } else {
                        for (i, item) in recent.iter().enumerate() {
                            let lbl = to_wide(&item.menu_label());
                            let _ = AppendMenuW(
                                hist_menu,
                                MF_STRING,
                                (MENU_HIST_BASE as usize) + i,
                                PCWSTR(lbl.as_ptr()),
                            );
                        }
                        let _ = AppendMenuW(hist_menu, MF_SEPARATOR, 0, PCWSTR::null());
                        let clear_w = to_wide("Clear history");
                        let _ = AppendMenuW(hist_menu, MF_STRING, MENU_HIST_CLEAR as usize, PCWSTR(clear_w.as_ptr()));
                    }
                    let hist_lbl = to_wide("Recent captures");
                    let _ = AppendMenuW(menu, MF_POPUP, hist_menu.0 as usize, PCWSTR(hist_lbl.as_ptr()));
                }
            }

            if !self.pins.is_empty() {
                let close_pins_w = to_wide(&format!("Close all pins ({})", self.pins.len()));
                let _ = AppendMenuW(menu, MF_STRING, MENU_CLOSE_PINS as usize, PCWSTR(close_pins_w.as_ptr()));
            }

            let _ = AppendMenuW(menu, MF_STRING, MENU_SETTINGS as usize, PCWSTR(settings_w.as_ptr()));
            let upd_label = match &self.available_update {
                Some(info) => format!("Update to v{}…", info.version),
                None => "Check for updates…".to_string(),
            };
            let upd_w = to_wide(&upd_label);
            let _ = AppendMenuW(menu, MF_STRING, MENU_CHECK_UPDATES as usize, PCWSTR(upd_w.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, MENU_EXIT as usize, PCWSTR(exit_w.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                Some(0),
                self.hwnd,
                None,
            );
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);

            let id = cmd.0 as u32;
            match id {
                MENU_OPEN => self.open_surface(),
                MENU_SETTINGS => self.show_settings(false),
                MENU_CLOSE_PINS => self.close_all_pins(),
                MENU_CHECK_UPDATES => {
                    if let Some(info) = self.available_update.clone() {
                        self.prompt_and_apply_update(info);
                    } else {
                        self.start_update_check(true);
                    }
                }
                MENU_HIST_CLEAR => history::clear(),
                MENU_EXIT => {
                    let _ = DestroyWindow(self.hwnd);
                }
                n if n >= MENU_HIST_BASE && (n - MENU_HIST_BASE) < recent.len() as u32 => {
                    let idx = (n - MENU_HIST_BASE) as usize;
                    match &recent[idx] {
                        HistoryItem::Text(t) => {
                            let _ = copy_text_to_clipboard(self.hwnd, t);
                        }
                        HistoryItem::Color { hex, .. } => {
                            let _ = copy_text_to_clipboard(self.hwnd, hex);
                        }
                        HistoryItem::Image { image, .. } => {
                            let _ = copy_bgra_to_clipboard(self.hwnd, image);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn open_surface(&mut self) {
        if self.opening || !self.overlays.is_empty() || self.recording {
            return;
        }
        self.opening = true;

        self.restore_settings_after_surface = !self.settings_hwnd.is_invalid()
            && unsafe { IsWindowVisible(self.settings_hwnd).as_bool() };
        if self.restore_settings_after_surface {
            settings_ui::hide_settings_window(self.settings_hwnd);
            std::thread::sleep(std::time::Duration::from_millis(60));
        }

        let mut pt = POINT::default();
        unsafe { let _ = GetCursorPos(&mut pt); }
        let cursor = PointI::new(pt.x, pt.y);

        match capture_all_monitors(cursor) {
            Ok(frames) if !frames.is_empty() => {
                self.overlays = overlay::open_overlays(frames, &self.settings, self.hwnd);
                hooks::set_overlay_open(!self.overlays.is_empty());
            }
            _ => {
                if self.restore_settings_after_surface && !self.settings_hwnd.is_invalid() {
                    settings_ui::show_settings_window(self.settings_hwnd);
                    self.restore_settings_after_surface = false;
                }
            }
        }
        self.opening = false;
    }

    fn close_surfaces(&mut self) {
        hooks::set_overlay_open(false);
        if !self.overlays.is_empty() {
            overlay::close_overlays(&mut self.overlays);
        }
        if self.restore_settings_after_surface && !self.settings_hwnd.is_invalid() {
            settings_ui::show_settings_window(self.settings_hwnd);
        }
        self.restore_settings_after_surface = false;
        trim_working_set();
    }
}

pub fn run() -> i32 {
    let mutex_w = to_wide(SINGLETON_MUTEX);
    let hmutex = match unsafe { CreateMutexW(None, false, PCWSTR(mutex_w.as_ptr())) } {
        Ok(h) => h,
        Err(_) => return 1,
    };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        notify_first_instance();
        unsafe { let _ = CloseHandle(hmutex); }
        return 0;
    }

    let mut settings = AppSettings::load();
    let is_first_run = !settings.first_run_completed;
    if is_first_run {
        settings.first_run_completed = true;
        settings.save();
    }

    worker::set_hardware_acceleration(settings.hardware_acceleration);
    history::set_enabled(settings.save_history);
    startup_refresh_if_enabled();

    let class_w = to_wide(HOST_CLASS);
    let hmod = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(host_wnd_proc),
        hInstance: hmod.into(),
        lpszClassName: PCWSTR(class_w.as_ptr()),
        ..Default::default()
    };
    unsafe { let _ = RegisterClassW(&wc); }

    let state = Box::new(HostState::new(settings.clone()));
    let ptr = Box::into_raw(state);

    let title_w = to_wide("ScreenToSearchHost");
    let hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(class_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hmod.into()),
            Some(ptr as *const _),
        )
    } {
        Ok(h) if !h.is_invalid() => h,
        _ => {
            unsafe {
                drop(Box::from_raw(ptr));
                let _ = CloseHandle(hmutex);
            }
            return 1;
        }
    };

    unsafe {
        let st = &mut *ptr;
        st.add_tray_icon();
        if is_first_run {
            st.show_settings(true);
        }
    }
    hooks::install(hwnd, &settings);
    start_singleton_pipe_listener(hwnd);
    trim_working_set();

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = CloseHandle(hmutex);
    }
    0
}

fn notify_first_instance() {
    let pipe_w = to_wide(SINGLETON_PIPE);
    for _ in 0..10 {
        if let Ok(h) = unsafe {
            CreateFileW(
                PCWSTR(pipe_w.as_ptr()),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        } {
            let msg = b"SHOW_SETTINGS";
            let mut written = 0u32;
            unsafe {
                let _ = WriteFile(h, Some(msg), Some(&mut written), None);
                let _ = CloseHandle(h);
            }
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn start_singleton_pipe_listener(host_hwnd: HWND) {
    let raw = host_hwnd.0 as isize;
    std::thread::spawn(move || {
        let pipe_w = to_wide(SINGLETON_PIPE);
        loop {
            let hpipe = unsafe {
                CreateNamedPipeW(
                    PCWSTR(pipe_w.as_ptr()),
                    PIPE_ACCESS_INBOUND,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    4,
                    256,
                    256,
                    0,
                    None,
                )
            };
            if hpipe == INVALID_HANDLE_VALUE {
                std::thread::sleep(std::time::Duration::from_millis(250));
                continue;
            }
            let _ = unsafe { ConnectNamedPipe(hpipe, None) };
            let mut buf = [0u8; 64];
            let mut read = 0u32;
            let _ = unsafe { ReadFile(hpipe, Some(&mut buf), Some(&mut read), None) };
            if read > 0 && buf[..read as usize].starts_with(b"SHOW_SETTINGS") {
                unsafe {
                    let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_APP_SHOW_SETTINGS, WPARAM(0), LPARAM(0));
                }
            }
            unsafe {
                let _ = DisconnectNamedPipe(hpipe);
                let _ = CloseHandle(hpipe);
            }
        }
    });
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = unsafe { &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW) };
        let ptr = cs.lpCreateParams as *mut HostState;
        if !ptr.is_null() {
            unsafe {
                (*ptr).hwnd = hwnd;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            }
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };

    match msg {
        WM_APP_TRAY => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_RBUTTONUP {
                st.show_tray_menu();
            } else if ev == WM_LBUTTONDBLCLK {
                st.show_settings(false);
            }
            LRESULT(0)
        }
        WM_INPUT => {
            hooks::handle_raw_input(lparam);
            LRESULT(0)
        }
        WM_APP_HOLD_PRESSED => {
            if !st.recording && st.overlays.is_empty() && !st.opening {
                if st.settings.hold_milliseconds <= 0 {
                    // Instant trigger mode: open immediately on press
                    if hooks::mark_long_hold() {
                        st.open_surface();
                    }
                } else {
                    // Pre-warm OCR worker during the hold window to hide cold-start latency
                    worker::prewarm_async();
                    let ms = st.settings.hold_milliseconds.clamp(50, 2000) as u32;
                    unsafe { let _ = SetTimer(Some(hwnd), HOLD_TIMER_ID, ms, None); }
                }
            }
            LRESULT(0)
        }
        WM_APP_HOLD_RELEASED => {
            unsafe { let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID); }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == HOLD_TIMER_ID {
                unsafe { let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID); }
                if !st.recording && st.overlays.is_empty() && hooks::mark_long_hold() {
                    st.open_surface();
                }
            }
            LRESULT(0)
        }
        WM_APP_OVERLAY_CLOSED => {
            st.close_surfaces();
            LRESULT(0)
        }
        WM_APP_PIN_CAPTURE => {
            let req = unsafe { Box::from_raw(lparam.0 as *mut PinCaptureRequest) };
            st.close_surfaces();
            if let Some(pin_hwnd) = pin::create_pin_window(req.image, req.screen_x, req.screen_y) {
                st.pins.push(pin_hwnd);
            }
            LRESULT(0)
        }
        WM_APP_SAVE_CAPTURE => {
            let img = unsafe { Box::from_raw(lparam.0 as *mut RawBgraImage) };
            st.close_surfaces();
            let _ = save_bgra_as_png_dialog(hwnd, &img);
            LRESULT(0)
        }
        WM_APP_TRY_CAPTURE => {
            st.open_surface();
            LRESULT(0)
        }
        WM_APP_CHECK_UPDATES => {
            if let Some(info) = st.available_update.clone() {
                st.prompt_and_apply_update(info);
            } else {
                st.start_update_check(true);
            }
            LRESULT(0)
        }
        WM_APP_UPDATE_CHECK_DONE => {
            st.update_busy = false;
            let boxed = unsafe { Box::from_raw(lparam.0 as *mut (bool, Result<UpdateCheckResult, String>)) };
            let (interactive, result) = *boxed;
            match result {
                Ok(UpdateCheckResult::Available(info)) => {
                    let lbl = format!("Update v{}", info.version);
                    if !st.settings_hwnd.is_invalid() {
                        settings_ui::set_update_label(st.settings_hwnd, &lbl);
                    }
                    st.available_update = Some(info.clone());
                    if interactive {
                        st.prompt_and_apply_update(info);
                    }
                }
                Ok(UpdateCheckResult::UpToDate(latest)) => {
                    if !st.settings_hwnd.is_invalid() {
                        settings_ui::set_update_label(st.settings_hwnd, "Up to date");
                    }
                    if interactive {
                        let title = to_wide("Screen to Search");
                        let msg = to_wide(&format!(
                            "You are on the latest version (v{}, latest v{latest}).",
                            updater::CURRENT_VERSION
                        ));
                        unsafe {
                            let _ = MessageBoxW(Some(hwnd), PCWSTR(msg.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONINFORMATION);
                        }
                    }
                }
                Err(err) => {
                    if !st.settings_hwnd.is_invalid() {
                        settings_ui::set_update_label(st.settings_hwnd, "Check updates");
                    }
                    if interactive {
                        let title = to_wide("Screen to Search — Update Check Failed");
                        let msg = to_wide(&format!("Could not check for updates:\n{err}"));
                        unsafe {
                            let _ = MessageBoxW(Some(hwnd), PCWSTR(msg.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONERROR);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_APP_UPDATE_APPLY_DONE => {
            st.update_busy = false;
            let boxed = unsafe { Box::from_raw(lparam.0 as *mut (ReleaseInfo, Result<(), String>)) };
            let (info, res) = *boxed;
            match res {
                Ok(()) => {
                    unsafe { let _ = DestroyWindow(hwnd); }
                }
                Err(err) => {
                    if !st.settings_hwnd.is_invalid() {
                        settings_ui::set_update_label(st.settings_hwnd, &format!("Update v{}", info.version));
                    }
                    let title = to_wide("Screen to Search — Update Failed");
                    let msg = to_wide(&format!(
                        "Verified update failed:\n{err}\n\nOpen the GitHub release page instead?"
                    ));
                    let ans = unsafe {
                        MessageBoxW(Some(hwnd), PCWSTR(msg.as_ptr()), PCWSTR(title.as_ptr()), MB_YESNO | MB_ICONERROR)
                    };
                    if ans == IDYES {
                        crate::win_util::open_url(&info.html_url);
                    }
                }
            }
            LRESULT(0)
        }
        WM_APP_SHOW_SETTINGS => {
            st.show_settings(false);
            LRESULT(0)
        }
        WM_APP_SETTINGS_UPDATED => {
            if let Some(updated) = settings_ui::read_settings_from_window(st.settings_hwnd) {
                worker::set_hardware_acceleration(updated.hardware_acceleration);
                history::set_enabled(updated.save_history);
                hooks::update_policy(&updated);
                st.settings = updated;
                st.settings.save();
                if !st.recording {
                    hooks::set_shortcut(st.settings.shortcut);
                }
            }
            LRESULT(0)
        }
        WM_APP_RECORDING_CHANGED => {
            st.recording = wparam.0 != 0;
            unsafe { let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID); }
            if st.recording {
                hooks::set_shortcut(ShortcutBinding::DISABLED);
            } else {
                hooks::set_shortcut(st.settings.shortcut);
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST | WM_DISPLAYCHANGE => {
            unsafe { let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID); }
            hooks::reset();
            if !st.overlays.is_empty() {
                st.close_surfaces();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID); }
            st.close_surfaces();
            st.close_all_pins();
            if !st.settings_hwnd.is_invalid() {
                unsafe { let _ = DestroyWindow(st.settings_hwnd); }
                st.settings_hwnd = HWND::default();
            }
            st.remove_tray_icon();
            hooks::uninstall();
            worker::shutdown_worker();
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ if st.taskbar_created_msg != 0 && msg == st.taskbar_created_msg => {
            st.tray_added = false;
            st.add_tray_icon();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[allow(dead_code)]
fn _keep(_: Option<HANDLE>) {
    let _ = ptr::null::<u8>();
}
