use std::collections::BTreeMap;

use crate::{entities, models::RectI, selection::OcrHit};

#[derive(Debug, Clone)]
pub struct Item {
    pub bounds: RectI,
    pub text: String,
    pub in_column: bool,
}

impl Item {
    pub fn cents(&self) -> Option<i64> {
        let (_, value, negative) = currency(&self.text)?;
        let (cents, _, _) = unambiguous_price(value, negative)?;
        Some(cents)
    }

    pub fn format_cents(&self, cents: i64) -> Option<String> {
        let (unit, value, negative) = currency(&self.text)?;
        let (_, decimal, _) = unambiguous_price(value, negative)?;
        Some(format_amount(unit, decimal, cents))
    }
}

#[derive(Debug, Clone)]
pub struct Matches {
    pub label: String,
    pub items: Vec<Item>,
    /// The clicked example's index in `items`.
    pub seed: usize,
}

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    Price(String),
    Code(String),
    Email,
    Percent,
    Number,
    Word(String),
}

impl Kind {
    fn label(&self) -> String {
        match self {
            Self::Price(_) => "Prices".into(),
            Self::Code(prefix) => format!("{} codes", prefix.trim_end_matches(['-', '_'])),
            Self::Email => "Emails".into(),
            Self::Percent => "Percentages".into(),
            Self::Number => "Numbers".into(),
            Self::Word(_) => "Same word".into(),
        }
    }
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn grouped_integer(s: &str, separator: char) -> bool {
    let mut groups = s.split(separator);
    groups.next().is_some_and(|g| digits(g) && g.len() <= 3)
        && groups.all(|g| digits(g) && g.len() == 3)
}

// Return the cents and the decimal/grouping characters, if their roles are clear.
fn number(s: &str) -> Option<(i64, Option<char>, Option<char>)> {
    let (negative, s) = if let Some(rest) = s.strip_prefix('-') {
        (true, rest)
    } else {
        (false, s.strip_prefix('+').unwrap_or(s))
    };
    let mut decimal = None;
    let mut grouping = None;
    let mut integer = s;
    let mut fraction = 0;
    if let Some(pos) = s.rfind(['.', ',']) {
        let sep = s.as_bytes()[pos] as char;
        let tail = &s[pos + 1..];
        if digits(tail) && tail.len() <= 2 {
            decimal = Some(sep);
            integer = &s[..pos];
            fraction = tail.parse::<i64>().ok()? * if tail.len() == 1 { 10 } else { 1 };
        }
    }
    let integer = if digits(integer) {
        integer.to_owned()
    } else {
        let sep = integer.chars().find(|c| matches!(c, '.' | ','))?;
        if Some(sep) == decimal || !grouped_integer(integer, sep) {
            return None;
        }
        grouping = Some(sep);
        integer.replace(sep, "")
    };
    let cents = integer
        .parse::<i64>()
        .ok()?
        .checked_mul(100)?
        .checked_add(fraction)?;
    Some((if negative { -cents } else { cents }, decimal, grouping))
}

fn currency(s: &str) -> Option<(&str, &str, bool)> {
    let (s, negative) = s
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .or_else(|| s.strip_prefix('-'))
        .map_or((s, false), |s| (s, true));
    for unit in [
        "$", "€", "£", "¥", "₹", "₩", "USD", "EUR", "GBP", "CAD", "AUD", "INR", "JPY", "CHF",
        "CNY", "KRW",
    ] {
        if let Some(value) = s.strip_prefix(unit) {
            return Some((unit, value.trim(), negative));
        }
        if let Some(value) = s.strip_suffix(unit) {
            return Some((unit, value.trim(), negative));
        }
    }
    None
}

fn classify(s: &str) -> Option<Kind> {
    if let Some((unit, value, negative)) = currency(s) {
        if number(value).is_some() && !(negative && value.starts_with(['-', '+'])) {
            return Some(Kind::Price(unit.into()));
        }
    }
    if let Some(value) = s.strip_suffix('%') {
        if number(value.trim()).is_some() {
            return Some(Kind::Percent);
        }
    }
    if s.contains('@') && entities::detect_entities(s).email.as_deref() == Some(s) {
        return Some(Kind::Email);
    }
    if let Some(pos) = s.find(|c: char| c.is_ascii_digit()) {
        let (prefix, suffix) = s.split_at(pos);
        let letters = prefix.trim_end_matches(['-', '_']);
        if !letters.is_empty()
            && letters.bytes().all(|b| b.is_ascii_alphabetic())
            && prefix.len() - letters.len() <= 1
            && digits(suffix)
        {
            return Some(Kind::Code(prefix.to_ascii_uppercase()));
        }
    }
    if number(s).is_some() {
        return Some(Kind::Number);
    }
    if !s.is_empty() && s.chars().all(char::is_alphabetic) {
        return Some(Kind::Word(s.to_lowercase()));
    }
    None
}

fn clean(s: &str) -> &str {
    let s = s
        .trim()
        .trim_matches(['[', ']', '{', '}', '"', '\'', '!', '?', ';', ':']);
    // Preserve accounting parentheses, including partial OCR tokens.
    if matches!(s, "(" | ")")
        || s.chars().any(|c| c.is_ascii_digit())
        || currency(s.trim_matches(['(', ')'])).is_some()
    {
        s
    } else {
        s.trim_end_matches(['.', ',']).trim_matches(['(', ')'])
    }
}

fn nearby(a: &OcrHit, b: &OcrHit) -> bool {
    let a = a.word.bounds;
    let b = b.word.bounds;
    let height = a.height.min(b.height);
    let gap = b.x - a.right();
    gap >= -height * 0.25
        && gap <= (height * 0.6).max(3.0)
        && (a.y + a.height / 2.0 - b.y - b.height / 2.0).abs() <= height * 0.6
}

fn rect(hit: &OcrHit) -> Option<RectI> {
    let b = hit.word.bounds;
    // Leave room for integer rectangle unions and edge computations.
    let limit = i32::MAX as f64 / 2.0;
    if b.width <= 0.0
        || b.height <= 0.0
        || ![b.x, b.y, b.right(), b.bottom()]
            .iter()
            .all(|v| v.abs() < limit)
    {
        return None;
    }
    Some(b.to_rect_i32())
}

fn joins_structured(parts: &[&str], kind: &Kind) -> bool {
    match kind {
        Kind::Price(_) => {
            matches!(parts, ["-" | "−", _] | ["(", _, ")"])
                || matches!(parts, ["-" | "−", marker, n] if currency(marker).is_some_and(|(_, value, _)| value.is_empty()) && number(n).is_some())
                || parts.len() == 2
                    && parts
                        .iter()
                        .any(|p| currency(p).is_some_and(|(_, value, _)| value.is_empty()))
                    && parts.iter().any(|p| number(p).is_some())
        }
        Kind::Percent => parts.len() == 2 && parts.last() == Some(&"%"),
        Kind::Code(_) => match parts {
            [prefix, suffix] => prefix.ends_with(['-', '_']) && digits(suffix),
            [prefix, delimiter, suffix] => {
                prefix.bytes().all(|b| b.is_ascii_alphabetic())
                    && matches!(*delimiter, "-" | "_")
                    && digits(suffix)
            }
            _ => false,
        },
        Kind::Email => match parts {
            [local, domain] => local.ends_with('@') || domain.starts_with('@'),
            [_, delimiter, _] => *delimiter == "@",
            _ => false,
        },
        _ => false,
    }
}

struct Candidate {
    item: Item,
    kind: Kind,
    clicked: bool,
}

pub fn find_similar(hits: &[OcrHit], seed: usize) -> Option<Matches> {
    let mut lines = BTreeMap::<usize, Vec<usize>>::new();
    for (i, hit) in hits.iter().enumerate() {
        if rect(hit).is_some() {
            lines.entry(hit.line_index).or_default().push(i);
        }
    }
    let mut candidates = Vec::new();
    for indices in lines.values_mut() {
        indices.sort_by(|&a, &b| hits[a].word.bounds.x.total_cmp(&hits[b].word.bounds.x));
        let mut start = 0;
        while start < indices.len() {
            let mut parts = Vec::new();
            let mut best = None;
            let mut bounds = rect(&hits[indices[start]])?;
            for end in start..(start + 3).min(indices.len()) {
                let hit = &hits[indices[end]];
                if end > start && !nearby(&hits[indices[end - 1]], hit) {
                    break;
                }
                parts.push(clean(&hit.word.text));
                bounds = bounds.union(rect(hit)?);
                let mut text = parts.concat();
                if text.starts_with('−') {
                    text.replace_range(..'−'.len_utf8(), "-");
                }
                if let Some(kind) = classify(&text) {
                    if end == start || joins_structured(&parts, &kind) {
                        best = Some((
                            end,
                            Candidate {
                                item: Item {
                                    bounds,
                                    text,
                                    in_column: false,
                                },
                                kind,
                                clicked: indices[start..=end].contains(&seed),
                            },
                        ));
                    }
                }
            }
            if let Some((end, candidate)) = best {
                candidates.push(candidate);
                start = end + 1;
            } else {
                start += 1;
            }
        }
    }
    let origin = candidates.iter().find(|c| c.clicked)?;
    let label = origin.kind.label();
    let bounds = origin.item.bounds;
    let mut candidates: Vec<_> = candidates
        .iter()
        .filter(|c| c.kind == origin.kind)
        .collect();
    if candidates.len() < 2 {
        return None;
    }
    candidates.sort_by_key(|c| c.item.bounds.y + c.item.bounds.height / 2);
    // OCR can give separate line IDs to columns on one visual row.
    let mut row_start = 0;
    while row_start < candidates.len() {
        let row = candidates[row_start].item.bounds;
        let mut end = row_start + 1;
        while end < candidates.len() {
            let b = candidates[end].item.bounds;
            if (b.y + b.height / 2).abs_diff(row.y + row.height / 2)
                > (row.height.min(b.height) / 2) as u32
            {
                break;
            }
            end += 1;
        }
        candidates[row_start..end].sort_by_key(|c| c.item.bounds.x);
        row_start = end;
    }
    let seed = candidates.iter().position(|c| c.clicked)?;
    let items = candidates
        .into_iter()
        .map(|c| {
            let mut item = c.item.clone();
            let tolerance = (bounds.height.min(item.bounds.height) / 2).max(5) as u32;
            item.in_column = bounds.x.abs_diff(item.bounds.x) <= tolerance
                || bounds.right().abs_diff(item.bounds.right()) <= tolerance;
            item
        })
        .collect();
    Some(Matches { label, items, seed })
}

/// Sum prices with consistent, unambiguous decimal and digit-grouping conventions.
fn unambiguous_price(value: &str, negative: bool) -> Option<(i64, Option<char>, Option<char>)> {
    let (cents, decimal, grouping) = number(value)?;
    // A single separator with three following digits is ambiguous without a locale.
    if decimal.is_none() && grouping.is_some_and(|sep| value.matches(sep).count() == 1)
        || negative && value.starts_with(['-', '+'])
    {
        return None;
    }
    Some((if negative { -cents } else { cents }, decimal, grouping))
}

pub fn price_total<'a>(items: impl Iterator<Item = &'a Item>) -> Option<String> {
    let mut unit = None;
    let mut decimal = None;
    let mut grouping = None;
    let mut total = 0i64;
    for item in items {
        let (currency, value, negative) = currency(&item.text)?;
        if unit.is_some_and(|u| u != currency) {
            return None;
        }
        unit = Some(currency);
        let (cents, d, g) = unambiguous_price(value, negative)?;
        if d.is_some() && decimal.is_some() && d != decimal
            || g.is_some() && grouping.is_some() && g != grouping
        {
            return None;
        }
        decimal = decimal.or(d);
        grouping = grouping.or(g);
        if decimal.is_some() && decimal == grouping {
            return None;
        }
        total = total.checked_add(cents)?;
    }
    Some(format_amount(unit?, decimal, total))
}

fn format_amount(unit: &str, decimal: Option<char>, total: i64) -> String {
    let sign = if total < 0 { "-" } else { "" };
    let absolute = total.unsigned_abs();
    let separator = decimal.unwrap_or('.');
    let space = if unit.len() == 3 && unit.is_ascii() {
        " "
    } else {
        ""
    };
    format!(
        "{sign}{unit}{space}{}{separator}{:02}",
        absolute / 100,
        absolute % 100
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{OcrWord, PixelBounds};

    fn hit(text: &str, line_index: usize, x: f64, y: f64, width: f64) -> OcrHit {
        OcrHit {
            word: OcrWord {
                text: text.into(),
                bounds: PixelBounds::new(x, y, width, 14.0),
                space_before: None,
                characters: None,
            },
            line_index,
        }
    }

    #[test]
    fn similar_prices_reconstruct_and_sort_rows() {
        let hits = vec![
            hit("$10.00", 2, 72.0, 40.0, 48.0),
            hit("€3.00", 0, 180.0, 1.0, 40.0),
            hit("$2.50", 1, 220.0, 3.0, 40.0),
            hit("$", 0, 77.0, 1.0, 8.0),
            hit("2.50", 0, 87.0, 1.0, 33.0),
            hit("$2.50", 3, 80.0, 65.0, 40.0),
        ];
        for seed in [3, 4] {
            let m = find_similar(&hits, seed).unwrap();
            assert_eq!(m.label, "Prices");
            assert_eq!(m.seed, 0);
            assert_eq!(
                m.items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
                ["$2.50", "$2.50", "$10.00", "$2.50"]
            );
            assert_eq!(
                m.items.iter().map(|i| i.in_column).collect::<Vec<_>>(),
                [true, false, true, true]
            );
            assert_eq!(price_total(m.items.iter()).as_deref(), Some("$17.50"));
        }
    }

    #[test]
    fn similar_other_kinds_are_conservative() {
        let words = [
            "INV-104",
            "INV-29",
            "PO-20",
            "alice@ex.com",
            "b@ex.com",
            "5%",
            "1.5%",
            "42",
            "7",
            "BILL",
            "bill",
            "bills",
        ];
        let hits: Vec<_> = words
            .iter()
            .enumerate()
            .map(|(i, text)| hit(text, i, 10.0, i as f64 * 20.0, 50.0))
            .collect();
        for (seed, label) in [
            (0, "INV codes"),
            (3, "Emails"),
            (5, "Percentages"),
            (7, "Numbers"),
            (9, "Same word"),
        ] {
            let m = find_similar(&hits, seed).unwrap();
            assert_eq!(m.label, label);
            assert_eq!(m.items.len(), 2);
        }
        assert!(find_similar(&hits, 2).is_none());
        assert!(find_similar(&hits, hits.len()).is_none());
    }

    #[test]
    fn similar_split_codes_and_emails_leave_adjacent_words_alone() {
        let hits = vec![
            hit("Email", 0, 0.0, 0.0, 35.0),
            hit("alice@", 0, 38.0, 0.0, 40.0),
            hit("example.com", 0, 80.0, 0.0, 70.0),
            hit("b@example.com", 1, 40.0, 20.0, 100.0),
            hit("Code", 2, 0.0, 40.0, 32.0),
            hit("INV-", 2, 35.0, 40.0, 30.0),
            hit("104", 2, 67.0, 40.0, 20.0),
            hit("INV-123", 3, 40.0, 60.0, 70.0),
            hit("Email,", 4, 40.0, 80.0, 45.0),
            hit("email.", 5, 40.0, 100.0, 45.0),
        ];
        let emails = find_similar(&hits, 2).unwrap();
        assert_eq!(emails.items[0].text, "alice@example.com");
        let codes = find_similar(&hits, 6).unwrap();
        assert_eq!(codes.items[0].text, "INV-104");
        assert_eq!(find_similar(&hits, 0).unwrap().items.len(), 3);
    }

    #[test]
    fn preserves_a_detached_minus_and_rejects_truncated_prices() {
        let hits = [
            hit("−", 0, 0.0, 0.0, 8.0),
            hit("$2.50", 0, 10.0, 0.0, 40.0),
            hit("$5.75", 1, 10.0, 20.0, 40.0),
            hit("$1.", 2, 10.0, 40.0, 18.0),
        ];
        let m = find_similar(&hits, 1).unwrap();
        assert_eq!(m.items.len(), 2);
        assert_eq!(price_total(m.items.iter()).as_deref(), Some("$3.25"));
    }

    #[test]
    fn similar_totals_reject_ambiguous_or_mixed_formats() {
        let item = |text: &str| Item {
            text: text.into(),
            bounds: RectI::default(),
            in_column: true,
        };
        for values in [["$1,200", "$2.50"], ["$1,00", "$2.50"], ["$1.00", "€2.00"]] {
            let items = values.map(item);
            assert!(price_total(items.iter()).is_none());
        }
        let items = [item("$1,234.50"), item("-$2.00"), item("$-2.00")];
        assert_eq!(items[1].cents(), Some(-200));
        assert_eq!(price_total(items.iter()).as_deref(), Some("$1230.50"));
        let items = [item("€1.234,50"), item("€2,50")];
        assert_eq!(price_total(items.iter()).as_deref(), Some("€1237,00"));
        assert_eq!(items[0].format_cents(250).as_deref(), Some("€2,50"));
        let items = [item("($2.00)"), item("$4.00")];
        assert_eq!(items[0].cents(), Some(-200));
        assert_eq!(price_total(items.iter()).as_deref(), Some("$2.00"));
    }
}
