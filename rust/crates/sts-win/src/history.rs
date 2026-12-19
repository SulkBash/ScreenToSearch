use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use sts_core::models::RawBgraImage;

const MAX_HISTORY_ITEMS: usize = 10;

#[derive(Clone)]
pub enum HistoryItem {
    Text(String),
    Color { hex: String, rgb: String },
    Image { image: Arc<RawBgraImage>, label: String },
}

impl HistoryItem {
    pub fn menu_label(&self) -> String {
        match self {
            Self::Text(t) => {
                let single: String = t
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                let mut truncated: String = single.chars().take(42).collect();
                if single.chars().count() > 42 {
                    truncated.push('…');
                }
                format!("Text: {truncated}")
            }
            Self::Color { hex, rgb } => format!("Color: {hex} ({rgb})"),
            Self::Image { label, .. } => format!("Image: {label}"),
        }
    }
}

struct HistoryStore {
    enabled: bool,
    items: VecDeque<HistoryItem>,
}

static STORE: OnceLock<Mutex<HistoryStore>> = OnceLock::new();

fn store() -> &'static Mutex<HistoryStore> {
    STORE.get_or_init(|| {
        Mutex::new(HistoryStore {
            enabled: true,
            items: VecDeque::with_capacity(MAX_HISTORY_ITEMS),
        })
    })
}

pub fn set_enabled(enabled: bool) {
    let mut guard = store().lock().unwrap();
    guard.enabled = enabled;
    if !enabled {
        guard.items.clear();
    }
}

pub fn push_text(text: String) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut guard = store().lock().unwrap();
    if !guard.enabled {
        return;
    }
    if let Some(HistoryItem::Text(prev)) = guard.items.front() {
        if prev == trimmed {
            return;
        }
    }
    guard.items.push_front(HistoryItem::Text(trimmed.to_string()));
    while guard.items.len() > MAX_HISTORY_ITEMS {
        guard.items.pop_back();
    }
}

pub fn push_color(hex: String, rgb: String) {
    let mut guard = store().lock().unwrap();
    if !guard.enabled {
        return;
    }
    if let Some(HistoryItem::Color { hex: prev, .. }) = guard.items.front() {
        if prev == &hex {
            return;
        }
    }
    guard.items.push_front(HistoryItem::Color { hex, rgb });
    while guard.items.len() > MAX_HISTORY_ITEMS {
        guard.items.pop_back();
    }
}

pub fn push_image(image: RawBgraImage) {
    let mut guard = store().lock().unwrap();
    if !guard.enabled {
        return;
    }
    let label = format!("{}×{} cutout", image.width, image.height);
    guard.items.push_front(HistoryItem::Image {
        image: Arc::new(image),
        label,
    });
    while guard.items.len() > MAX_HISTORY_ITEMS {
        guard.items.pop_back();
    }
}

pub fn snapshot() -> Vec<HistoryItem> {
    store().lock().unwrap().items.iter().cloned().collect()
}

pub fn clear() {
    store().lock().unwrap().items.clear();
}
