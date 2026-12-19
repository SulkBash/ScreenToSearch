use super::*;
use sts_core::similar::{Item, Matches, find_similar, price_total};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReviewAction {
    Open,
    Back,
    Step(bool),
    Toggle(usize),
    Column,
    Check,
    Breakdown,
    CopyList,
    CopySum,
    CopyMath,
}

use ReviewAction::*;

pub(super) struct Review {
    matches: Matches,
    active: bool,
    focus: usize,
    column: bool,
    excluded: HashSet<usize>,
    // Keep the user's list untouched while trying an arithmetic explanation.
    check: Option<PriceCheck>,
}

struct PriceCheck {
    included: HashSet<usize>,
    // When the first term is itself a sum, let the user substitute its rows.
    subtotal: Option<(usize, Vec<usize>)>,
}

impl PriceCheck {
    fn alternative(&self) -> Option<&'static str> {
        let (subtotal, parts) = self.subtotal.as_ref()?;
        if self.included.contains(subtotal) && parts.iter().all(|i| !self.included.contains(i)) {
            Some("Use items")
        } else if !self.included.contains(subtotal)
            && parts.iter().all(|i| self.included.contains(i))
        {
            Some("Use subtotal")
        } else {
            None
        }
    }
}

impl Review {
    fn new(matches: Matches) -> Self {
        Self {
            focus: matches.seed,
            matches,
            active: false,
            column: false,
            excluded: HashSet::new(),
            check: None,
        }
    }

    pub(super) fn offer(&self) -> String {
        format!("Select similar ({})", self.matches.items.len())
    }

    fn above(&self, i: usize) -> bool {
        let item = &self.matches.items[i];
        let target = &self.matches.items[self.matches.seed];
        item.in_column && item.bounds.y + item.bounds.height / 2 < target.bounds.top()
    }

    fn visible(&self, i: usize) -> bool {
        if self.check.is_some() {
            self.above(i)
        } else {
            !self.column || self.matches.items[i].in_column
        }
    }

    fn selected(&self, i: usize) -> bool {
        self.visible(i)
            && self.check.as_ref().map_or_else(
                || !self.excluded.contains(&i),
                |check| check.included.contains(&i),
            )
    }

    fn indices(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        (0..self.matches.items.len()).filter(|&i| self.visible(i))
    }

    fn chosen(&self) -> impl Iterator<Item = &Item> {
        self.indices()
            .filter(|&i| self.selected(i))
            .map(|i| &self.matches.items[i])
    }

    fn can_check(&self) -> bool {
        let seed = self.matches.seed;
        let above = (0..self.matches.items.len()).filter(|&i| self.above(i));
        above.clone().take(2).count() == 2
            && price_total(above.chain([seed]).map(|i| &self.matches.items[i])).is_some()
    }

    // Each prefix sum points to the latest possible start of a run of at
    // least two terms. This finds both total and subtotal in one linear pass.
    fn start_check(&mut self) {
        let rows: Vec<_> = (0..self.matches.items.len())
            .filter(|&i| self.above(i))
            .collect();
        let mut prefixes = std::collections::HashMap::new();
        let mut sums = vec![0i128];
        let mut starts = Vec::new();
        for (pos, &i) in rows.iter().chain([&self.matches.seed]).enumerate() {
            let Some(cents) = self.matches.items[i].cents() else {
                return;
            };
            if pos >= 2 {
                prefixes.insert(sums[pos - 2], pos - 2);
            }
            let value = i128::from(cents);
            starts.push(prefixes.get(&(sums[pos] - value)).copied());
            sums.push(sums[pos] + value);
        }
        // If the total disagrees, avoid double counting a recognizable
        // subtotal plus its own inputs. Keep every earlier row adjustable.
        let start = starts[rows.len()]
            .or_else(|| {
                starts[..rows.len().saturating_sub(1)]
                    .iter()
                    .rposition(Option::is_some)
            })
            .unwrap_or(0);
        self.focus = rows[start];
        self.check = Some(PriceCheck {
            included: rows[start..].iter().copied().collect(),
            subtotal: starts[start].map(|first| (rows[start], rows[first..start].to_vec())),
        });
    }

    fn comparison(&self) -> Option<String> {
        let target = &self.matches.items[self.matches.seed];
        let sum = self
            .chosen()
            .try_fold(0i64, |acc, item| acc.checked_add(item.cents()?))?;
        let diff = sum.checked_sub(target.cents()?)?;
        if diff == 0 {
            return Some("Amounts match".into());
        }
        let amount = target.format_cents(diff.checked_abs()?)?;
        let direction = if diff > 0 { "over" } else { "short" };
        Some(format!("{amount} {direction}"))
    }

    pub(super) fn output(&self, action: ReviewAction) -> Option<String> {
        let values = || {
            self.chosen()
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>()
        };
        match action {
            CopyList if self.chosen().next().is_some() => Some(values().join("\r\n")),
            CopySum => price_total(self.chosen()),
            CopyMath if self.check.is_some() => {
                let total = price_total(self.chosen())?;
                let target = &self.matches.items[self.matches.seed].text;
                Some(format!(
                    "{} = {total}\r\nSelected total {target} · {}",
                    values().join(" + "),
                    self.comparison()?
                ))
            }
            _ => None,
        }
    }

    pub(super) fn enabled(&self, action: ReviewAction) -> bool {
        match action {
            Open => !self.active,
            CopyList => self.chosen().next().is_some(),
            CopySum | CopyMath => self.output(action).is_some(),
            Check => self.check.is_some() || self.can_check(),
            Breakdown => self
                .check
                .as_ref()
                .and_then(PriceCheck::alternative)
                .is_some(),
            Column => self.check.is_none() && self.matches.items.iter().any(|item| !item.in_column),
            Toggle(i) => i < self.matches.items.len() && self.visible(i),
            _ => true,
        }
    }

    pub(super) fn item_at(&self, pt: PointI) -> Option<usize> {
        self.indices().find(|&i| {
            self.matches.items[i]
                .bounds
                .inflate(2, 2)
                .contains_pt(pt.x, pt.y)
        })
    }

    fn change(&mut self, action: ReviewAction) {
        match action {
            Open => self.active = true,
            Column => {
                self.column = !self.column;
                self.focus = self.matches.seed;
            }
            Check if self.check.is_some() => {
                self.check = None;
                self.focus = self.matches.seed;
            }
            Check => {
                self.active = true;
                self.start_check();
            }
            Breakdown => {
                let Some(check) = &mut self.check else { return };
                let Some((subtotal, parts)) = &check.subtotal else {
                    return;
                };
                if check.included.remove(subtotal) {
                    check.included.extend(parts);
                    self.focus = parts[0];
                } else {
                    for i in parts {
                        check.included.remove(i);
                    }
                    check.included.insert(*subtotal);
                    self.focus = *subtotal;
                }
            }
            Toggle(i) => {
                self.focus = i;
                let set = self
                    .check
                    .as_mut()
                    .map(|c| &mut c.included)
                    .unwrap_or(&mut self.excluded);
                if !set.remove(&i) {
                    set.insert(i);
                }
            }
            Step(forward) => {
                let len = self.matches.items.len();
                let step = if forward { 1 } else { len - 1 };
                loop {
                    self.focus = (self.focus + step) % len;
                    if self.visible(self.focus) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn preview(&self) -> (String, String) {
        let count = self.chosen().count();
        let total = price_total(self.chosen());
        let title = if self.check.is_some() {
            let target = &self.matches.items[self.matches.seed].text;
            let status = match (total, self.comparison()) {
                (Some(t), Some(c)) => format!("Sum {t}   ·   {c}"),
                _ if count == 0 => "Choose prices above".into(),
                _ => "Sum unavailable".into(),
            };
            format!("Checking {target}   ·   {status}")
        } else {
            let scope = if self.column {
                "This column"
            } else {
                &self.matches.label
            };
            let sum = total.map(|t| format!("   ·   Sum {t}")).unwrap_or_default();
            format!("{scope}   ·   {count} selected{sum}")
        };
        let current = &self.matches.items[self.focus];
        let pos = self.indices().take_while(|&i| i < self.focus).count() + 1;
        let n = self.indices().count();
        let state = if self.selected(self.focus) {
            "Included"
        } else {
            "Excluded"
        };
        let focused = format!("{pos} of {n}   ·   {state}   ·   {}", current.text);
        let body = if self.check.is_some() && count > 0 {
            let terms = self
                .chosen()
                .map(|i| i.text.as_str())
                .take(6)
                .collect::<Vec<_>>()
                .join(" + ");
            let summary = if count <= 6 && terms.chars().count() <= 43 {
                terms
            } else {
                format!("{count} prices selected")
            };
            format!("{summary}\n{focused}   ·   Click to adjust")
        } else {
            format!("{focused}\nClick a match to toggle it, or use arrows and Space.")
        };
        (title, body)
    }

    fn panel(&self, width: i32, height: i32, w: i32, h: i32, edge: i32) -> RectI {
        let right = (width - w - edge).max(edge);
        let bottom = (height - h - edge).max(edge);
        let seed = self.matches.items[self.matches.seed].bounds;
        let focus = self.matches.items[self.focus].bounds;
        // Prefer a stable corner that leaves source values uncovered.
        [(right, bottom), (edge, bottom), (right, edge), (edge, edge)]
            .map(|(x, y)| RectI::new(x, y, w, h))
            .into_iter()
            .min_by_key(|p| {
                (
                    p.intersects(focus),
                    p.intersects(seed),
                    self.matches
                        .items
                        .iter()
                        .filter(|item| p.intersects(item.bounds))
                        .count(),
                )
            })
            .unwrap()
    }
}

impl SurfaceState {
    pub(super) fn suggest_matches(&self) -> Option<Review> {
        let sel = self.selection.as_ref()?;
        if self.ocr_scanning || sel.selected_words.as_ref()?.len() != 1 {
            return None;
        }
        let seed = sel.first_word?;
        // Undo can restore a selection made before the final OCR pass.
        let word = &self.hits.get(seed)?.word;
        if word.text.trim() != sel.text.trim() || !sel.bounds.intersects(word.bounds.to_rect_i32())
        {
            return None;
        }
        find_similar(&self.hits, seed).map(Review::new)
    }

    pub(super) fn review(&self) -> Option<&Review> {
        self.similar.as_ref().filter(|r| r.active)
    }

    pub(super) fn primary_review_button(&self, action: ButtonAction) -> bool {
        let ButtonAction::Review(action) = action else {
            return false;
        };
        let primary = match self.review() {
            Some(r) if r.check.is_some() => CopyMath,
            Some(_) => CopyList,
            None if self
                .action_buttons
                .iter()
                .any(|b| b.action == ButtonAction::Review(Check)) =>
            {
                Check
            }
            None => Open,
        };
        action == primary
    }

    pub(super) fn review_key(&mut self, vk: u32, ctrl: bool, shift: bool) {
        let Some(r) = self.review() else { return };
        let action = match vk {
            0x1B | 0x08 | 0x4D => Back,
            0x25 | 0x26 => Step(false),
            0x27 | 0x28 => Step(true),
            0x09 => Step(!shift),
            0x20 => Toggle(r.focus),
            0x43 if ctrl && shift => {
                if r.check.is_some() {
                    CopyMath
                } else {
                    CopySum
                }
            }
            0x43 if ctrl => CopyList,
            0x43 => Column,
            0x54 => Check,
            0x42 => Breakdown,
            _ => return,
        };
        self.review_action(action);
    }

    pub(super) fn review_action(&mut self, action: ReviewAction) {
        let Some(r) = &mut self.similar else { return };
        if !r.enabled(action) || self.copied_feedback.is_some() {
            return;
        }
        if let Some(output) = r.output(action) {
            if copy_text_to_clipboard(self.hwnd, &output).is_ok() {
                history::push_text(output);
                self.trigger_copied_feedback(ButtonAction::Review(action));
            }
            return;
        }
        self.hover_btn = None;
        if action == Back {
            self.layout_toolbar();
            self.layout_selection_panels();
        } else {
            r.change(action);
            self.hover_word = None;
            self.hover_line = None;
            self.hover_qr = None;
            self.toolbar_buttons.clear();
            self.toolbar_rect = RectI::default();
            self.layout_review();
        }
        self.invalidate_all();
    }

    fn layout_review(&mut self) {
        let Some(r) = self.review() else { return };
        let pad = self.s(10);
        let gap = self.s(6);
        let width = self.s(452).min(self.width - pad * 2);
        let panel = r.panel(self.width, self.height, width, self.s(166), pad);
        let mut top = vec![("←", Step(false), 46), ("→", Step(true), 46)];
        top.push((
            if r.selected(r.focus) {
                "Exclude"
            } else {
                "Include"
            },
            Toggle(r.focus),
            88,
        ));
        if r.enabled(Column) {
            top.push((
                if r.column {
                    "All columns"
                } else {
                    "This column"
                },
                Column,
                112,
            ));
        }
        if let Some(label) = r.check.as_ref().and_then(PriceCheck::alternative) {
            top.push((label, Breakdown, 118));
        }
        if r.enabled(Check) {
            top.push((
                if r.check.is_some() {
                    "End check"
                } else {
                    "Check total"
                },
                Check,
                116,
            ));
        }
        let mut bottom = vec![("Back", Back, 76)];
        if r.check.is_some() {
            bottom.push(("Copy math", CopyMath, 124));
        } else if r.matches.items[r.matches.seed].cents().is_some() {
            bottom.push(("Copy sum", CopySum, 124));
        }
        bottom.push(("Copy list", CopyList, 124));
        let mut buttons = Vec::new();
        for (row, y) in [(top, 82), (bottom, 122)] {
            let units = row.iter().map(|b| b.2).sum::<i32>();
            let available = width - 2 * pad - gap * (row.len() as i32 - 1);
            let mut x = panel.x + pad;
            for (label, action, weight) in row {
                let w = available * weight / units;
                buttons.push(UiButton {
                    rect: RectI::new(x, panel.y + self.s(y), w, self.s(34)),
                    label: label.into(),
                    action: ButtonAction::Review(action),
                    swatch_rgb: None,
                });
                x += w + gap;
            }
        }
        self.action_panel_rect = panel;
        self.action_buttons = buttons;
    }

    pub(super) fn draw_review_d2d(&self, d2d: &D2dOverlayRenderer, r: &Review) {
        for i in r.indices() {
            let b = self.review_bounds(&r.matches.items[i]);
            if r.selected(i) {
                d2d.draw_unshaded_rect(b);
                d2d.draw_text_pill(b);
            } else {
                d2d.draw_hover_pill(b);
            }
            if i == r.focus {
                d2d.draw_selection_rect(b.inflate(4, 4), false, self.dpi);
            }
        }
        if r.check.is_some() {
            let target = self.review_bounds(&r.matches.items[r.matches.seed]);
            d2d.draw_unshaded_rect(target);
            d2d.draw_selection_rect(target, false, self.dpi);
        }
    }

    pub(super) fn draw_review_gdi(&self, dc: HDC, src: HDC, r: &Review, ox: i32, oy: i32) {
        for (i, item) in r.matches.items.iter().enumerate() {
            let target = r.check.is_some() && i == r.matches.seed;
            if !target && !r.visible(i) {
                continue;
            }
            let b = self.review_bounds(item);
            if target || r.selected(i) {
                unsafe {
                    let _ = BitBlt(
                        dc,
                        b.x + ox,
                        b.y + oy,
                        b.width,
                        b.height,
                        Some(src),
                        b.x,
                        b.y,
                        SRCCOPY,
                    );
                }
                draw_highlight_box(dc, b, ox, oy);
            } else {
                draw_focus_rect(dc, b, ox, oy);
            }
            if target || i == r.focus {
                draw_outline(dc, b.inflate(4, 4), None, ox, oy);
            }
        }
    }

    fn review_bounds(&self, item: &Item) -> RectI {
        item.bounds
            .inflate((item.bounds.height / 6).max(2), 1)
            .intersect(RectI::new(0, 0, self.width, self.height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt(values: &[&str]) -> Review {
        Review::new(Matches {
            label: "Prices".into(),
            items: values
                .iter()
                .enumerate()
                .map(|(i, s)| Item {
                    text: s.to_string(),
                    in_column: true,
                    bounds: RectI::new(100, (i as i32) * 30, 60, 18),
                })
                .collect(),
            seed: values.len() - 1,
        })
    }

    #[test]
    fn explain_and_expand_subtotal_without_double_counting() {
        let mut r = receipt(&["$8.50", "$4.25", "$12.75", "$1.02", "$13.77"]);
        assert!(r.enabled(Check));
        r.change(Check);
        assert_eq!(r.output(CopyList).unwrap(), "$12.75\r\n$1.02");
        assert!(r.enabled(Breakdown));
        r.change(Breakdown);
        assert_eq!(
            r.output(CopyMath).unwrap(),
            "$8.50 + $4.25 + $1.02 = $13.77\r\nSelected total $13.77 · Amounts match"
        );
        r.change(Toggle(0));
        assert!(!r.enabled(Breakdown));
        assert_eq!(r.comparison().unwrap(), "$8.50 short");
        r.change(Toggle(0));
        r.change(Breakdown);
        assert_eq!(r.output(CopyList).unwrap(), "$12.75\r\n$1.02");
    }

    #[test]
    fn mismatch_keeps_subtotal_and_signed_discounts() {
        let mut r = receipt(&["€4,00", "€4,00", "€8,00", "-€0,30", "€7,71"]);
        r.change(Check);
        assert_eq!(r.comparison().unwrap(), "€0,01 short");
        r.change(Toggle(3));
        assert_eq!(r.comparison().unwrap(), "€0,29 over");
        r.change(Toggle(2));
        assert!(!r.enabled(CopyMath));
        assert!(!r.enabled(CopyList));
        assert!(!r.preview().0.contains("match"));
    }

    #[test]
    fn no_cherry_picking_or_cross_column_matches() {
        let mut r = receipt(&["$1", "$5", "$6", "$4", "$5", "$5"]);
        r.matches.items[2].in_column = false;
        r.matches.seed = 4;
        r.change(Open);
        r.change(Toggle(1));
        r.change(Column);
        let original = r.output(CopyList);
        assert_eq!(original.as_deref(), Some("$1\r\n$4\r\n$5\r\n$5"));
        r.change(Check);
        assert_eq!(r.output(CopyList).unwrap(), "$1\r\n$5\r\n$4");
        assert_eq!(r.comparison().unwrap(), "$5.00 over");
        assert!(!r.enabled(Toggle(4)));
        r.change(Step(false));
        assert_eq!(r.focus, 3);
        r.change(Step(false));
        assert_eq!(r.focus, 1);
        r.change(Check);
        assert_eq!(r.output(CopyList), original);
    }

    #[test]
    fn uncertain_amounts_are_copyable_but_not_checkable() {
        for values in [["$1,234", "$2", "$1236"], ["$1,20", "$2.00", "$3.20"]] {
            let r = receipt(&values);
            assert!(!r.enabled(Check));
            assert!(!r.enabled(CopySum));
            assert_eq!(r.output(CopyList).unwrap(), values.join("\r\n"));
        }
        assert!(!receipt(&["$1", "$1"]).enabled(Check));
    }
}
