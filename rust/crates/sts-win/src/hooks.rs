use std::cell::RefCell;

use sts_core::settings::{
    AppSettings, ShortcutBinding, MOD_ALT, MOD_CONTROL, MOD_NONE, MOD_SHIFT, MOD_WINDOWS,
    VK_MBUTTON_CODE, VK_XBUTTON1_CODE, VK_XBUTTON2_CODE,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_KEYUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, VIRTUAL_KEY,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEKEYBOARD,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT,
    MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_MBUTTONDOWN,
    WM_MBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::win_util::{foreground_process_name, is_foreground_fullscreen_app};

const LLKHF_INJECTED: u32 = 0x10;
const LLMHF_INJECTED: u32 = 0x01;
const RI_KEY_BREAK: u16 = 0x0001;

pub const WM_APP_HOLD_PRESSED: u32 = 0x8000 + 21;
pub const WM_APP_HOLD_RELEASED: u32 = 0x8000 + 22;

struct HookState {
    shortcut: ShortcutBinding,
    pause_in_fullscreen: bool,
    excluded_apps: Vec<String>,
    host_hwnd: HWND,
    kb_hook: HHOOK,
    mouse_hook: HHOOK,
    held: bool,
    long_hold: bool,
    pressed_via_hook: bool,
    suppress_next_hook_up: bool,
    raw_registered: bool,
    overlay_open: bool,
    suppress_next_esc_up: bool,
}

thread_local! {
    static HOOK_STATE: RefCell<HookState> = RefCell::new(HookState {
        shortcut: ShortcutBinding::default(),
        pause_in_fullscreen: true,
        excluded_apps: Vec::new(),
        host_hwnd: HWND::default(),
        kb_hook: HHOOK::default(),
        mouse_hook: HHOOK::default(),
        held: false,
        long_hold: false,
        pressed_via_hook: false,
        suppress_next_hook_up: false,
        raw_registered: false,
        overlay_open: false,
        suppress_next_esc_up: false,
    });
}

pub fn install(host_hwnd: HWND, settings: &AppSettings) {
    HOOK_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.host_hwnd = host_hwnd;
        st.shortcut = settings.shortcut;
        st.pause_in_fullscreen = settings.pause_in_fullscreen;
        st.excluded_apps = settings.excluded_apps.clone();
        if st.kb_hook.is_invalid() {
            unsafe {
                let hmod = GetModuleHandleW(None).ok();
                if let Ok(hook) = SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(ll_keyboard_proc),
                    hmod.map(Into::into),
                    0,
                ) {
                    st.kb_hook = hook;
                }
            }
        }
        sync_mouse_hook_locked(&mut st);
        let want_raw = (st.shortcut.is_enabled() && !st.shortcut.is_mouse_button()) || st.overlay_open;
        set_raw_input_locked(&mut st, want_raw);
    });
}

pub fn update_policy(settings: &AppSettings) {
    HOOK_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.pause_in_fullscreen = settings.pause_in_fullscreen;
        st.excluded_apps = settings.excluded_apps.clone();
    });
}

pub fn set_shortcut(shortcut: ShortcutBinding) {
    HOOK_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        reset_locked(&mut st);
        st.shortcut = shortcut;
        sync_mouse_hook_locked(&mut st);
        let want_raw = (st.shortcut.is_enabled() && !st.shortcut.is_mouse_button()) || st.overlay_open;
        set_raw_input_locked(&mut st, want_raw);
    });
}

pub fn set_overlay_open(open: bool) {
    HOOK_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.overlay_open = open;
        let want_raw = (st.shortcut.is_enabled() && !st.shortcut.is_mouse_button()) || st.overlay_open;
        set_raw_input_locked(&mut st, want_raw);
    });
}

pub fn mark_long_hold() -> bool {
    HOOK_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        if !st.held {
            return false;
        }
        st.long_hold = true;
        true
    })
}

pub fn reset() {
    HOOK_STATE.with(|cell| reset_locked(&mut cell.borrow_mut()));
}

pub fn uninstall() {
    HOOK_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        set_raw_input_locked(&mut st, false);
        if !st.kb_hook.is_invalid() {
            unsafe {
                let _ = UnhookWindowsHookEx(st.kb_hook);
            }
            st.kb_hook = HHOOK::default();
        }
        if !st.mouse_hook.is_invalid() {
            unsafe {
                let _ = UnhookWindowsHookEx(st.mouse_hook);
            }
            st.mouse_hook = HHOOK::default();
        }
        reset_locked(&mut st);
    });
}

fn sync_mouse_hook_locked(st: &mut HookState) {
    let want_mouse = st.shortcut.is_enabled() && st.shortcut.is_mouse_button();
    if want_mouse && st.mouse_hook.is_invalid() {
        unsafe {
            let hmod = GetModuleHandleW(None).ok();
            if let Ok(hook) = SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(ll_mouse_proc),
                hmod.map(Into::into),
                0,
            ) {
                st.mouse_hook = hook;
            }
        }
    } else if !want_mouse && !st.mouse_hook.is_invalid() {
        unsafe {
            let _ = UnhookWindowsHookEx(st.mouse_hook);
        }
        st.mouse_hook = HHOOK::default();
    }
}

fn should_suppress_for_foreground(pause_in_fullscreen: bool, excluded_apps: &[String]) -> bool {
    if !excluded_apps.is_empty() {
        if let Some(proc_name) = foreground_process_name() {
            let lower = proc_name.to_ascii_lowercase();
            let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
            let matched = excluded_apps.iter().any(|entry| {
                let e = entry.trim().to_ascii_lowercase();
                let e_stem = e.strip_suffix(".exe").unwrap_or(&e);
                !e.is_empty() && (e == lower || e_stem == stem)
            });
            if matched {
                return true;
            }
        }
    }
    if pause_in_fullscreen && is_foreground_fullscreen_app() {
        return true;
    }
    false
}

pub fn handle_raw_input(lparam: LPARAM) {
    let mut raw = RAWINPUT::default();
    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
    let header_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;
    let res = unsafe {
        GetRawInputData(
            HRAWINPUT(lparam.0 as *mut _),
            RID_INPUT,
            Some(&mut raw as *mut _ as *mut _),
            &mut size,
            header_size,
        )
    };
    if res == u32::MAX || (res as usize) < std::mem::size_of::<RAWINPUTHEADER>() {
        return;
    }
    if raw.header.dwType != RIM_TYPEKEYBOARD.0 {
        return;
    }
    let kb = unsafe { raw.data.keyboard };
    if kb.VKey == 0xFF {
        return;
    }
    let pressed = (kb.Flags & RI_KEY_BREAK) == 0;
    on_raw_key(kb.VKey as u32, pressed);
}

fn on_raw_key(vkey: u32, pressed: bool) {
    let (post_msg, host, replay_shortcut) = HOOK_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.overlay_open && vkey == 0x1B && pressed {
            return (crate::overlay::WM_APP_OVERLAY_CLOSED, st.host_hwnd, None);
        }
        if !st.shortcut.is_enabled() || st.shortcut.is_mouse_button() || vkey != st.shortcut.key {
            return (0u32, HWND::default(), None);
        }
        if pressed {
            if st.held
                || !modifiers_match(st.shortcut)
                || should_suppress_for_foreground(st.pause_in_fullscreen, &st.excluded_apps)
            {
                return (0, HWND::default(), None);
            }
            st.held = true;
            st.long_hold = false;
            st.pressed_via_hook = false;
            (WM_APP_HOLD_PRESSED, st.host_hwnd, None)
        } else if st.held {
            let replay = st.pressed_via_hook && !st.long_hold;
            let suppressed = st.pressed_via_hook;
            let sc = st.shortcut;
            reset_locked(&mut st);
            st.suppress_next_hook_up = suppressed;
            (WM_APP_HOLD_RELEASED, st.host_hwnd, if replay { Some(sc) } else { None })
        } else {
            (0, HWND::default(), None)
        }
    });

    if let Some(sc) = replay_shortcut {
        replay_tap(sc);
    }
    if post_msg != 0 && !host.is_invalid() {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(host),
                post_msg,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        let (swallow, post_msg, host, replay_sc) = HOOK_STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            if (kb.flags.0 & LLKHF_INJECTED) != 0 {
                return (false, 0u32, HWND::default(), None);
            }
            if kb.vkCode == 0x1B {
                if st.overlay_open && (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN) {
                    st.suppress_next_esc_up = true;
                    return (true, crate::overlay::WM_APP_OVERLAY_CLOSED, st.host_hwnd, None);
                }
                if st.suppress_next_esc_up && (msg == WM_KEYUP || msg == WM_SYSKEYUP) {
                    st.suppress_next_esc_up = false;
                    return (true, 0, HWND::default(), None);
                }
            }
            if !st.shortcut.is_enabled()
                || st.shortcut.is_mouse_button()
                || kb.vkCode != st.shortcut.key
            {
                return (false, 0u32, HWND::default(), None);
            }

            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                st.suppress_next_hook_up = false;
                if !st.held
                    && (!modifiers_match(st.shortcut)
                        || should_suppress_for_foreground(st.pause_in_fullscreen, &st.excluded_apps))
                {
                    return (false, 0, HWND::default(), None);
                }
                if !st.held {
                    st.held = true;
                    st.long_hold = false;
                    st.pressed_via_hook = true;
                    return (true, WM_APP_HOLD_PRESSED, st.host_hwnd, None);
                }
                return (st.pressed_via_hook, 0, HWND::default(), None);
            }

            if msg == WM_KEYUP || msg == WM_SYSKEYUP {
                if st.suppress_next_hook_up {
                    st.suppress_next_hook_up = false;
                    return (true, 0, HWND::default(), None);
                }
                if !st.held {
                    return (false, 0, HWND::default(), None);
                }
                let replay = st.pressed_via_hook && !st.long_hold;
                let suppressed = st.pressed_via_hook;
                let sc = st.shortcut;
                reset_locked(&mut st);
                return (
                    suppressed,
                    WM_APP_HOLD_RELEASED,
                    st.host_hwnd,
                    if replay { Some(sc) } else { None },
                );
            }

            (false, 0, HWND::default(), None)
        });

        if let Some(sc) = replay_sc {
            replay_tap(sc);
        }
        if post_msg != 0 && !host.is_invalid() {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(host),
                    post_msg,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        if swallow {
            return LRESULT(1);
        }
    }

    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn ll_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let ms = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        if (ms.flags & LLMHF_INJECTED) == 0 {
            let button_event: Option<(u32, bool)> = match msg {
                WM_MBUTTONDOWN => Some((VK_MBUTTON_CODE, true)),
                WM_MBUTTONUP => Some((VK_MBUTTON_CODE, false)),
                WM_XBUTTONDOWN => {
                    let xbtn = (ms.mouseData >> 16) & 0xFFFF;
                    if xbtn == 1 {
                        Some((VK_XBUTTON1_CODE, true))
                    } else if xbtn == 2 {
                        Some((VK_XBUTTON2_CODE, true))
                    } else {
                        None
                    }
                }
                WM_XBUTTONUP => {
                    let xbtn = (ms.mouseData >> 16) & 0xFFFF;
                    if xbtn == 1 {
                        Some((VK_XBUTTON1_CODE, false))
                    } else if xbtn == 2 {
                        Some((VK_XBUTTON2_CODE, false))
                    } else {
                        None
                    }
                }
                _ => None,
            };

            if let Some((btn_vk, pressed)) = button_event {
                let (swallow, post_msg, host, replay_sc) = HOOK_STATE.with(|cell| {
                    let mut st = cell.borrow_mut();
                    if st.overlay_open || !st.shortcut.is_enabled() || st.shortcut.key != btn_vk {
                        return (false, 0u32, HWND::default(), None);
                    }
                    if pressed {
                        if !st.held
                            && (!modifiers_match(st.shortcut)
                                || should_suppress_for_foreground(
                                    st.pause_in_fullscreen,
                                    &st.excluded_apps,
                                ))
                        {
                            return (false, 0, HWND::default(), None);
                        }
                        if !st.held {
                            st.held = true;
                            st.long_hold = false;
                            st.pressed_via_hook = true;
                            return (true, WM_APP_HOLD_PRESSED, st.host_hwnd, None);
                        }
                        return (st.pressed_via_hook, 0, HWND::default(), None);
                    } else if st.held {
                        let replay = st.pressed_via_hook && !st.long_hold;
                        let suppressed = st.pressed_via_hook;
                        let sc = st.shortcut;
                        reset_locked(&mut st);
                        return (
                            suppressed,
                            WM_APP_HOLD_RELEASED,
                            st.host_hwnd,
                            if replay { Some(sc) } else { None },
                        );
                    }
                    (false, 0, HWND::default(), None)
                });

                if let Some(sc) = replay_sc {
                    replay_tap(sc);
                }
                if post_msg != 0 && !host.is_invalid() {
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                            Some(host),
                            post_msg,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                if swallow {
                    return LRESULT(1);
                }
            }
        }
    }

    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn set_raw_input_locked(st: &mut HookState, enabled: bool) {
    if enabled == st.raw_registered || st.host_hwnd.is_invalid() {
        return;
    }
    let dev = RAWINPUTDEVICE {
        usUsagePage: 0x01,
        usUsage: 0x06,
        dwFlags: if enabled { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if enabled { st.host_hwnd } else { HWND::default() },
    };
    if unsafe { RegisterRawInputDevices(&[dev], std::mem::size_of::<RAWINPUTDEVICE>() as u32) }.is_ok() {
        st.raw_registered = enabled;
    }
}

fn reset_locked(st: &mut HookState) {
    st.held = false;
    st.long_hold = false;
    st.pressed_via_hook = false;
    st.suppress_next_hook_up = false;
}

pub fn current_modifiers() -> u32 {
    let mut mods = MOD_NONE;
    if is_down(0x11) { mods |= MOD_CONTROL; }
    if is_down(0x12) { mods |= MOD_ALT; }
    if is_down(0x10) { mods |= MOD_SHIFT; }
    if is_down(0x5B) || is_down(0x5C) { mods |= MOD_WINDOWS; }
    mods
}

fn modifiers_match(sc: ShortcutBinding) -> bool {
    (current_modifiers() & sc.modifiers) == sc.modifiers
}

fn is_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

fn replay_tap(sc: ShortcutBinding) {
    if sc.is_mouse_button() {
        let (down_flag, up_flag, data) = match sc.key {
            VK_MBUTTON_CODE => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0u32),
            VK_XBUTTON1_CODE => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 1u32),
            VK_XBUTTON2_CODE => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 2u32),
            _ => return,
        };
        let inputs = [
            INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        mouseData: data,
                        dwFlags: down_flag,
                        ..Default::default()
                    },
                },
            },
            INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        mouseData: data,
                        dwFlags: up_flag,
                        ..Default::default()
                    },
                },
            },
        ];
        unsafe {
            let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
        return;
    }

    let missing = sc.modifiers & !current_modifiers();
    const MOD_KEYS: [(u32, u16); 4] = [
        (MOD_CONTROL, 0x11),
        (MOD_ALT, 0x12),
        (MOD_SHIFT, 0x10),
        (MOD_WINDOWS, 0x5B),
    ];
    let mut inputs = Vec::with_capacity(10);
    for &(m, vk) in &MOD_KEYS {
        if (missing & m) != 0 {
            inputs.push(key_input(vk, false));
        }
    }
    inputs.push(key_input(sc.key as u16, false));
    inputs.push(key_input(sc.key as u16, true));
    for &(m, vk) in MOD_KEYS.iter().rev() {
        if (missing & m) != 0 {
            inputs.push(key_input(vk, true));
        }
    }
    unsafe {
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn key_input(vk: u16, keyup: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                dwFlags: if keyup { KEYEVENTF_KEYUP } else { Default::default() },
                ..Default::default()
            },
        },
    }
}
