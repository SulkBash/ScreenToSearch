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
