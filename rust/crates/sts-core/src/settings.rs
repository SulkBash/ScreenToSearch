use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const MOD_NONE: u32 = 0;
pub const MOD_CONTROL: u32 = 1;
pub const MOD_ALT: u32 = 2;
pub const MOD_SHIFT: u32 = 4;
pub const MOD_WINDOWS: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ShortcutBinding {
    pub key: u32,
    pub modifiers: u32,
}

impl Default for ShortcutBinding {
    fn default() -> Self {
        Self { key: 0x14, modifiers: MOD_NONE } // Caps Lock
    }
}

pub const VK_MBUTTON_CODE: u32 = 0x04;
pub const VK_XBUTTON1_CODE: u32 = 0x05;
pub const VK_XBUTTON2_CODE: u32 = 0x06;

impl ShortcutBinding {
    pub const DISABLED: Self = Self { key: 0, modifiers: MOD_NONE };

    pub fn is_enabled(self) -> bool {
        self.key != 0
    }

    pub fn is_mouse_button(self) -> bool {
        matches!(self.key, VK_MBUTTON_CODE | VK_XBUTTON1_CODE | VK_XBUTTON2_CODE)
    }

    pub fn is_valid(self) -> bool {
        self.key <= 0xFE
            && (self.modifiers & !(MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_WINDOWS)) == 0
            && !matches!(
                self.key,
                0x01 | 0x02 | 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0 | 0xA1 | 0xA2 | 0xA3 | 0xA4 | 0xA5
            )
    }

    pub fn display_name(self) -> String {
        if !self.is_enabled() {
            return "No shortcut set".to_string();
        }
        let mut parts: Vec<String> = Vec::with_capacity(5);
        if (self.modifiers & MOD_CONTROL) != 0 {
            parts.push("Ctrl".into());
        }
        if (self.modifiers & MOD_ALT) != 0 {
            parts.push("Alt".into());
        }
        if (self.modifiers & MOD_SHIFT) != 0 {
            parts.push("Shift".into());
        }
        if (self.modifiers & MOD_WINDOWS) != 0 {
            parts.push("Win".into());
        }
        let key_name = match self.key {
            VK_MBUTTON_CODE => "Middle Click".to_string(),
            VK_XBUTTON1_CODE => "Mouse 4".to_string(),
            VK_XBUTTON2_CODE => "Mouse 5".to_string(),
            0x14 => "Caps Lock".to_string(),
            0x2D => "Insert".to_string(),
            0x91 => "Scroll Lock".to_string(),
            0x20 => "Space".to_string(),
            0x09 => "Tab".to_string(),
            0x70..=0x87 => format!("F{}", self.key - 0x6F),
            0x30..=0x39 | 0x41..=0x5A => (self.key as u8 as char).to_string(),
            other => format!("Key 0x{other:02X}"),
        };
        parts.push(key_name);
        parts.join(" + ")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AppSettings {
    #[serde(default = "default_lang")]
    pub language: String,
    #[serde(default = "default_engine")]
    pub search_engine: String,
    #[serde(default)]
    pub shortcut: ShortcutBinding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_key: Option<i32>,
    #[serde(default = "default_hold")]
    pub hold_milliseconds: i32,
    #[serde(default)]
    pub launch_at_sign_in: bool,
    #[serde(default)]
    pub hardware_acceleration: bool,
    #[serde(default = "default_true")]
    pub pause_in_fullscreen: bool,
    #[serde(default)]
    pub excluded_apps: Vec<String>,
    #[serde(default)]
    pub quick_copy_on_release: bool,
    #[serde(default = "default_true")]
    pub save_history: bool,
    #[serde(default = "default_true")]
    pub first_run_completed: bool,
}

fn default_lang() -> String {
    "en".to_string()
}
fn default_engine() -> String {
    "google".to_string()
}
fn default_hold() -> i32 {
    350
}
fn default_true() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: default_lang(),
            search_engine: default_engine(),
            shortcut: ShortcutBinding::default(),
            shortcut_key: None,
            hold_milliseconds: default_hold(),
            launch_at_sign_in: false,
            hardware_acceleration: false,
            pause_in_fullscreen: true,
            excluded_apps: Vec::new(),
            quick_copy_on_release: false,
            save_history: true,
            first_run_completed: false,
        }
    }
}

impl AppSettings {
    pub fn path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("CircleToSearch").join("settings.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut settings: Self = serde_json::from_str(&raw).unwrap_or_default();
        if let Some(legacy) = settings.shortcut_key.take() {
            let vk = match legacy {
                0 => 0x14,
                1 => 0x77,
                k if k > 0 => k as u32,
                _ => 0,
            };
            settings.shortcut = ShortcutBinding { key: vk, modifiers: MOD_NONE };
        }
        if !settings.shortcut.is_valid() {
            settings.shortcut = ShortcutBinding::DISABLED;
        }
        settings.hold_milliseconds = settings.hold_milliseconds.clamp(0, 1000);
        settings.excluded_apps.retain(|s| !s.trim().is_empty());
        settings
    }

    pub fn is_app_excluded(&self, process_name: &str) -> bool {
        let needle = process_name.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return false;
        }
        let stem = needle.strip_suffix(".exe").unwrap_or(&needle);
        self.excluded_apps.iter().any(|entry| {
            let e = entry.trim().to_ascii_lowercase();
            let e_stem = e.strip_suffix(".exe").unwrap_or(&e);
            !e.is_empty() && (e == needle || e_stem == stem)
        })
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string(self) {
            let _ = fs::write(path, json);
        }
    }
}

pub const LANGUAGES: &[(&str, &str)] = &[
    ("English", "en"),
    ("Spanish", "es"),
    ("French", "fr"),
    ("German", "de"),
    ("Portuguese", "pt"),
    ("Italian", "it"),
    ("Japanese", "ja"),
    ("Korean", "ko"),
    ("Chinese (Simplified)", "zh-CN"),
    ("Arabic", "ar"),
    ("Hindi", "hi"),
    ("Russian", "ru"),
];

pub const SEARCH_ENGINES: &[(&str, &str)] = &[
    ("Google", "google"),
    ("Bing", "bing"),
    ("DuckDuckGo", "duckduckgo"),
];

pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

pub fn search_url(engine: &str, text: &str) -> String {
    let q = percent_encode(text.trim());
    match engine {
        "bing" => format!("https://www.bing.com/search?q={q}"),
        "duckduckgo" => format!("https://duckduckgo.com/?q={q}"),
        _ => format!("https://www.google.com/search?q={q}"),
    }
}

pub fn translate_url(language: &str, text: &str) -> String {
    format!(
        "https://translate.google.com/?sl=auto&tl={}&text={}&op=translate",
        percent_encode(language),
        percent_encode(text.trim())
    )
}

pub fn get_web_link(text: &str) -> Option<String> {
    let trimmed = text;
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    if host.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    Some(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backwards_compatible_settings_deserialization_and_mouse_shortcuts() {
        let old_json = r#"{"Language":"ja","SearchEngine":"duckduckgo","Shortcut":{"Key":20,"Modifiers":0},"HoldMilliseconds":350,"LaunchAtSignIn":true,"HardwareAcceleration":false}"#;
        let parsed: AppSettings = serde_json::from_str(old_json).unwrap();
        assert_eq!(parsed.language, "ja");
        assert_eq!(parsed.search_engine, "duckduckgo");
        assert!(parsed.pause_in_fullscreen);
        assert!(parsed.save_history);
        assert!(!parsed.quick_copy_on_release);
        // Existing users upgrading from v0.9.1 should not be treated as first-run
        assert!(parsed.first_run_completed);

        // Fresh default settings DO show first-run onboarding
        assert!(!AppSettings::default().first_run_completed);

        let mid = ShortcutBinding { key: VK_MBUTTON_CODE, modifiers: MOD_NONE };
        assert!(mid.is_valid());
        assert!(mid.is_mouse_button());
        assert_eq!(mid.display_name(), "Middle Click");

        let m4 = ShortcutBinding { key: VK_XBUTTON1_CODE, modifiers: MOD_CONTROL };
        assert!(m4.is_valid());
        assert!(m4.is_mouse_button());
        assert_eq!(m4.display_name(), "Ctrl + Mouse 4");
    }
}
