use crate::models::OcrWord;

pub fn is_cjk(c: char) -> bool {
    matches!(
        c,
        '\u{2E80}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7AF}'
            | '\u{F900}'..='\u{FAFF}'
    )
}

pub fn contains_cjk(text: &str) -> bool {
    text.chars().any(is_cjk)
}

pub fn is_rtl(c: char) -> bool {
    matches!(
        c,
        '\u{0590}'..='\u{05FF}' // Hebrew
            | '\u{0600}'..='\u{06FF}' // Arabic
            | '\u{0700}'..='\u{074F}' // Syriac
            | '\u{0750}'..='\u{077F}' // Arabic Supplement
            | '\u{0780}'..='\u{07BF}' // Thaana
            | '\u{08A0}'..='\u{08FF}' // Arabic Extended-A
            | '\u{FB50}'..='\u{FDFF}' // Arabic Presentation Forms-A
            | '\u{FE70}'..='\u{FEFF}' // Arabic Presentation Forms-B
    )
}

pub fn contains_rtl(text: &str) -> bool {
    text.chars().any(is_rtl)
}

/// Returns true only when strong RTL script letters clearly dominate strong LTR letters.
pub fn is_predominantly_rtl<'a>(texts: impl IntoIterator<Item = &'a str>) -> bool {
    let mut rtl = 0usize;
    let mut ltr = 0usize;
    for t in texts {
        for c in t.chars() {
            if is_rtl(c) {
                rtl += 1;
            } else if c.is_alphabetic() {
                ltr += 1;
            }
        }
    }
    rtl > 0 && rtl >= ltr
}

fn is_ltr_or_numeric_token(text: &str) -> bool {
    if contains_rtl(text) {
        return false;
    }
    text.chars().any(|c| c.is_alphanumeric())
}

/// Orders visual tokens `(text, visual_center_x)` in logical RTL reading order:
/// right-to-left overall, while preserving left-to-right order inside contiguous
/// embedded LTR/numeric runs (e.g. English phrases or dates inside an Arabic sentence).
pub fn order_rtl_visual_indices(items: &[(&str, f64)]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| items[b].1.total_cmp(&items[a].1));
    let mut i = 0;
    while i < order.len() {
        if is_ltr_or_numeric_token(items[order[i]].0) {
            let start = i;
            while i < order.len() && is_ltr_or_numeric_token(items[order[i]].0) {
                i += 1;
            }
            if i - start > 1 {
                order[start..i].reverse();
            }
        } else {
            i += 1;
        }
    }
    order
}

pub fn join_words<'a>(words: impl IntoIterator<Item = &'a OcrWord>) -> String {
    let mut out = String::new();
    let mut prev: Option<&OcrWord> = None;
    for word in words {
        if let Some(p) = prev {
            let add_space = match word.space_before {
                Some(true) => true,
                None => needs_space(&p.text, &word.text),
                Some(false) => missing_punctuation_space(p, word),
            };
            if add_space {
                out.push(' ');
            }
        }
        out.push_str(&word.text);
        prev = Some(word);
    }
    out
}

pub fn join_parts<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for part in parts {
        if part.is_empty() {
            continue;
        }
        if !out.is_empty() && needs_space(&out, part) {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

pub fn spaces_from_line(line: &str, words: &[&str]) -> Vec<Option<bool>> {
    let mut spaces = vec![None; words.len()];
    let mut offset = 0usize;
    for (i, w) in words.iter().enumerate() {
        if let Some(rel) = line[offset..].find(w) {
            let found = offset + rel;
            let between = &line[offset..found];
            spaces[i] = Some(found > offset && between.chars().all(char::is_whitespace));
            offset = found + w.len();
        }
    }
    spaces
}

fn is_punctuation(c: char) -> bool {
    c.is_ascii_punctuation() || (!c.is_alphanumeric() && !c.is_whitespace() && !is_cjk(c))
}

fn needs_space(left: &str, right: &str) -> bool {
    let Some(first) = right.chars().next() else {
        return false;
    };
    let mut left_chars = left.chars().rev();
    let Some(last) = left_chars.next() else {
        return false;
    };
    if is_cjk(last) && is_cjk(first) {
        return false;
    }
    if is_punctuation(first) || matches!(last, '(' | '[' | '{') {
        return false;
    }
    if matches!(last, '.' | ',') && first.is_ascii_digit() {
        if let Some(prev) = left_chars.next() {
            if prev.is_ascii_digit() {
                return false;
            }
        }
    }
    true
}

fn missing_punctuation_space(left: &OcrWord, right: &OcrWord) -> bool {
    let Some(last) = left.text.chars().last() else {
        return false;
    };
    let Some(first) = right.text.chars().next() else {
        return false;
    };
    if !matches!(last, ',' | '.') || !first.is_alphanumeric() {
        return false;
    }
    if last == ',' && first.is_alphabetic() {
        return true;
    }
    if last == '.' && first.is_uppercase() {
        return true;
    }
    if first.is_ascii_digit() {
        let mut rev = left.text.chars().rev();
        let _ = rev.next();
        if rev.next().is_some_and(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    let gap = right.bounds.x - (left.bounds.x + left.bounds.width);
    gap >= (left.bounds.height.min(right.bounds.height) * 0.12).max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtl_detection_and_bidi_reordering() {
        assert!(!is_predominantly_rtl(["Hello", "World", "2026"]));
        assert!(!is_predominantly_rtl(["English", "and", "中文"]));
        assert!(is_predominantly_rtl(["مرحبا", "بالعالم"]));
        assert!(is_predominantly_rtl(["שלום", "עולם"]));

        // Visual left-to-right on screen: ["عالم"(10), "Hello"(80), "World"(150), "مرحبا"(230)]
        let visual = [("عالم", 10.0), ("Hello", 80.0), ("World", 150.0), ("مرحبا", 230.0)];
        let logical = order_rtl_visual_indices(&visual);
        let words: Vec<&str> = logical.iter().map(|&i| visual[i].0).collect();
        assert_eq!(words, vec!["مرحبا", "Hello", "World", "عالم"]);
    }
}
