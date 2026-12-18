//! The active window's controls for the local target check ("click Search",
//! "point to the Search button") and the numbers `show numbers` puts on
//! them. Pure: the accessibility backend reads the controls (UI Automation
//! on Windows) and hands them here, so the matching, the numbering and the
//! badge layout are tested on any OS.
//!
//! Names come from the app's screen text. They are data: they are matched
//! against what the person said, drawn on the overlay and named in a
//! confirmation, and never go to a model.
//!
//! The badge layout (beside the control when there is room, else on its
//! corner, crowded badges skipped) follows the idea of Opensky's
//! `app/controls/numbers.js` (MIT License, Copyright (c) 2026 Saad Kamal and
//! Opensky contributors); the code here is written for Heffy.

use std::time::{Duration, Instant};

/// At most this many controls get a number.
pub const MAX_NUMBERS: usize = 48;
/// Numbers disappear by themselves after this long.
pub const NUMBERS_LIFE: Duration = Duration::from_secs(20);
/// The longest name the brain may ask about.
pub const MAX_FIND_CHARS: usize = 120;
/// The longest control name kept (the confirmation and the label show it).
pub const MAX_NAME_CHARS: usize = 120;

/// Badge size at scale 1, in global screen units (a two-digit number fits).
pub const BADGE_W: f64 = 26.0;
pub const BADGE_H: f64 = 20.0;
/// Space between a control and its badge.
const BADGE_GAP: f64 = 4.0;

/// One control of the active window, as the backend read it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Control {
    /// The element table's role: button, link, tab, menuitem, checkbox,
    /// radio, row, cell, field, combobox.
    pub role: String,
    pub name: String,
    /// `[x, y, w, h]` in global screen units (physical pixels on Windows).
    pub rect: [f64; 4],
    pub enabled: bool,
    /// Inside a document (a web page, a mail body): its names are written
    /// by whoever wrote the page, so a click found by name there asks first.
    pub content: bool,
}

/// What the backend read for the window in front.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ActiveControls {
    /// An id of the window (its handle), to notice when another one comes
    /// to the front.
    pub window: u64,
    pub controls: Vec<Control>,
    /// Global points per badge point where the window is (Windows: its
    /// monitor's DPI / 96, since global points are pixels there); 0 or
    /// less counts as 1.
    pub scale: f64,
}

/// Roles a click or a number can choose.
pub const ROLES: [&str; 10] = [
    "button", "link", "tab", "menuitem", "checkbox", "radio", "row", "cell", "field", "combobox",
];

fn center(r: [f64; 4]) -> (f64, f64) {
    (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0)
}

fn contains(r: [f64; 4], (x, y): (f64, f64)) -> bool {
    x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3]
}

fn area(r: [f64; 4]) -> f64 {
    r[2].max(0.0) * r[3].max(0.0)
}

/// Lowercase words of letters and digits; an access key's `&` and a
/// trailing "..." disappear with the punctuation.
pub fn words(s: &str) -> Vec<String> {
    s.chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Words in what the person said that only name the kind of control, and
/// the roles each one allows.
const KIND_WORDS: [(&str, &[&str]); 11] = [
    ("button", &["button"]),
    ("link", &["link"]),
    ("tab", &["tab"]),
    ("checkbox", &["checkbox"]),
    ("check", &["checkbox"]),
    ("radio", &["radio"]),
    ("menu", &["menuitem"]),
    ("item", &["menuitem", "row", "cell", "tab"]),
    ("field", &["field", "combobox"]),
    ("box", &["field", "combobox", "checkbox"]),
    ("icon", &["button", "link"]),
];

/// The name the person said, without "the" and a trailing kind word
/// ("the Search button" -> ["search"], roles [button]).
pub fn query(said: &str) -> (Vec<String>, Option<Vec<&'static str>>) {
    let mut w = words(said);
    while w.first().is_some_and(|f| matches!(f.as_str(), "the" | "a" | "an" | "my" | "this" | "that")) {
        w.remove(0);
    }
    let mut roles: Option<Vec<&'static str>> = None;
    // "check box", "menu item", "text field", "search box": up to two kind words.
    for _ in 0..2 {
        let Some(last) = w.last() else { break };
        let Some((_, r)) = KIND_WORDS.iter().find(|(k, _)| k == last) else { break };
        if w.len() == 1 {
            break; // "the button": the kind word is the name
        }
        // "check box": box allows a field or a check box, check only the latter.
        let both: Vec<&'static str> = roles.iter().flatten().copied().filter(|x| r.contains(x)).collect();
        roles = Some(if both.is_empty() { r.to_vec() } else { both });
        w.pop();
        if w.last().is_some_and(|l| l == "text") {
            w.pop();
        }
    }
    (w, roles)
}

/// The result of a local target check.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    /// One clear match.
    One(Control),
    /// None, or several (how many): the model looks at the screen instead.
    Unclear(usize),
}

/// Two entries for the same target: one holds the other's centre and has
/// the same name (a split button and its part, a cell and its text).
fn same_target(a: &Control, b: &Control) -> bool {
    words(&a.name) == words(&b.name) && (contains(a.rect, center(b.rect)) || contains(b.rect, center(a.rect)))
}

/// Keeps the innermost of entries that are the same target: a click at its
/// centre lands on it.
fn distinct(found: Vec<&Control>) -> Vec<&Control> {
    let mut out: Vec<&Control> = Vec::new();
    for c in found {
        if let Some(i) = out.iter().position(|o| same_target(o, c)) {
            if area(c.rect) < area(out[i].rect) {
                out[i] = c;
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// "Search", "the Search button", "search box": the one control whose
/// whole name is exactly that (case, punctuation and spacing aside). A kind
/// word limits the roles. Part of a name never counts ("save" is not
/// "Don't save"): anything but one whole-name match is unclear, and the
/// model looks at the screen.
pub fn find(controls: &[Control], said: &str) -> Found {
    let (want, roles) = query(said);
    if want.is_empty() || said.chars().count() > MAX_FIND_CHARS {
        return Found::Unclear(0);
    }
    // The kind word may be part of the name too: "the search box" is the
    // field named "Search box" as well as a box named "Search".
    let mut whole = words(said);
    while whole.first().is_some_and(|f| matches!(f.as_str(), "the" | "a" | "an" | "my" | "this" | "that")) {
        whole.remove(0);
    }
    let named = |c: &&Control| {
        let have = words(&c.name);
        have == whole || (have == want && roles.as_ref().is_none_or(|r| r.contains(&c.role.as_str())))
    };
    let pick = distinct(controls.iter().filter(|c| c.rect[2] > 0.0 && c.rect[3] > 0.0).filter(named).collect());
    match pick.as_slice() {
        [one] => Found::One((*one).clone()),
        many => Found::Unclear(many.len()),
    }
}

/// `list` in reading order: top to bottom, a row being the controls whose top
/// edge lies within `slack` of the row's highest one, each row left to right.
fn rows<'a>(mut list: Vec<&'a Control>, slack: f64) -> Vec<&'a Control> {
    let order = |a: &&Control, b: &&Control| {
        a.rect[1].total_cmp(&b.rect[1]).then(a.rect[0].total_cmp(&b.rect[0])).then(a.name.cmp(&b.name))
    };
    list.sort_by(order);
    let mut out: Vec<&Control> = Vec::with_capacity(list.len());
    let mut row: Vec<&Control> = Vec::new();
    let mut top = f64::NEG_INFINITY;
    for c in list {
        if !row.is_empty() && c.rect[1] - top >= slack {
            row.sort_by(|a, b| a.rect[0].total_cmp(&b.rect[0]).then(a.rect[1].total_cmp(&b.rect[1])).then(a.name.cmp(&b.name)));
            out.append(&mut row);
        }
        if row.is_empty() {
            top = c.rect[1];
        }
        row.push(c);
    }
    row.sort_by(|a, b| a.rect[0].total_cmp(&b.rect[0]).then(a.rect[1].total_cmp(&b.rect[1])).then(a.name.cmp(&b.name)));
    out.append(&mut row);
    out
}

/// One numbered control and where its badge goes.
#[derive(Debug, Clone, PartialEq)]
pub struct Badge {
    pub n: u32,
    /// The badge's centre, in the same units as the control.
    pub at: [f64; 2],
    pub control: Control,
}

/// Numbers up to [`MAX_NUMBERS`] named, enabled controls inside `screen`
/// (`[x, y, w, h]`, global screen units, physical pixels on Windows), in
/// reading order. A control whose centre
/// lands on another, smaller control is skipped (a click there would press
/// the other one), and so are controls named like another one that overlaps
/// it. Each badge sits beside its control when there is room (left, right,
/// below, above) without covering a control or another badge; otherwise on
/// the control's top-left corner, unless another badge is already there.
pub fn number(controls: &[Control], screen: [f64; 4], scale: f64) -> Vec<Badge> {
    let k = if scale.is_finite() && scale > 0.0 { scale.clamp(1.0, 4.0) } else { 1.0 };
    let (badge_w, badge_h, gap) = (BADGE_W * k, BADGE_H * k, BADGE_GAP * k);
    let inside = |r: [f64; 4]| contains(screen, center(r)) && r[2] >= 4.0 && r[3] >= 4.0;
    let mut list: Vec<&Control> = controls
        .iter()
        .filter(|c| c.enabled && !words(&c.name).is_empty() && ROLES.contains(&c.role.as_str()) && inside(c.rect))
        .collect();
    list = distinct(list);
    // A click at the centre must land on this control, not a smaller one on top of it.
    let all = list.clone();
    list.retain(|c| !all.iter().any(|o| !std::ptr::eq(*o, *c) && area(o.rect) < area(c.rect) && contains(o.rect, center(c.rect))));
    // Reading order: rows (within half a badge of the row's first control),
    // then left to right. Rows are made first and then sorted by a key of
    // their own: a comparator that picks its axis from each pair's distance
    // is not a total order and can make the sort panic.
    list = rows(list, badge_h / 2.0);
    let rects: Vec<[f64; 4]> = list.iter().map(|c| c.rect).collect();
    let (hw, hh) = (badge_w / 2.0, badge_h / 2.0);
    let mut out: Vec<Badge> = Vec::new();
    let crowded = |out: &[Badge], x: f64, y: f64| out.iter().any(|b| (b.at[0] - x).abs() < badge_w + 2.0 && (b.at[1] - y).abs() < badge_h + 2.0);
    let on_screen = |x: f64, y: f64| x - hw >= screen[0] && y - hh >= screen[1] && x + hw <= screen[0] + screen[2] && y + hh <= screen[1] + screen[3];
    let covers_control = |x: f64, y: f64| {
        rects.iter().any(|r| x + hw > r[0] && x - hw < r[0] + r[2] && y + hh > r[1] && y - hh < r[1] + r[3])
    };
    // The side each column of controls (same left edge and width) took: a
    // list of rows keeps its badges on one side when that side has room.
    let mut columns: Vec<([f64; 2], usize)> = Vec::new();
    for c in list {
        let r = c.rect;
        let (cx, cy) = center(r);
        let sides = [
            (r[0] - hw - gap, cy),
            (r[0] + r[2] + hw + gap, cy),
            (cx, r[1] + r[3] + hh + gap),
            (cx, r[1] - hh - gap),
        ];
        let column = columns.iter().position(|(k, _)| (k[0] - r[0]).abs() < 2.0 && (k[1] - r[2]).abs() < 2.0);
        let first = column.map(|i| columns[i].1);
        let fits = |i: usize| {
            let (x, y) = sides[i];
            on_screen(x, y) && !covers_control(x, y) && !crowded(&out, x, y)
        };
        let side = first.filter(|&i| fits(i)).or_else(|| (0..sides.len()).find(|&i| fits(i)));
        if let Some(i) = side {
            match column {
                Some(j) => columns[j].1 = i,
                None => columns.push(([r[0], r[2]], i)),
            }
        }
        let at = match side.map(|i| sides[i]) {
            Some(p) => p,
            None => {
                // `clamp` panics when the region is smaller than a badge.
                let fit = |v: f64, lo: f64, hi: f64| v.max(lo).min(hi.max(lo));
                let x = fit(r[0] + hw, screen[0] + hw, screen[0] + screen[2] - hw);
                let y = fit(r[1] + hh, screen[1] + hh, screen[1] + screen[3] - hh);
                if crowded(&out, x, y) {
                    continue;
                }
                (x, y)
            }
        };
        out.push(Badge {
            n: out.len() as u32 + 1,
            at: [at.0.round(), at.1.round()],
            control: c.clone(),
        });
        if out.len() == MAX_NUMBERS {
            break;
        }
    }
    out
}

/// Why there are no controls to act on.
pub const UNSUPPORTED: &str = "unsupported";
pub const OWN_WINDOW: &str = "own_window";
pub const OFF_TARGET: &str = "off_target_app";
pub const SLOW_APP: &str = "slow_app";
/// Why a number cannot be clicked.
pub const NO_NUMBERS: &str = "no_numbers";
pub const NUMBERS_EXPIRED: &str = "expired";
pub const WINDOW_CHANGED: &str = "window_changed";
pub const NO_SUCH_NUMBER: &str = "no_such_number";
pub const CONTROL_GONE: &str = "gone";

/// The numbers on screen: which window, since when, what each one names.
#[derive(Debug, Clone)]
pub struct Numbers {
    pub window: u64,
    pub shown: Instant,
    pub badges: Vec<Badge>,
}

impl Numbers {
    /// Still valid at `now` with `front` the window in front.
    pub fn valid(&self, now: Instant, front: Option<u64>) -> Result<(), &'static str> {
        if now.saturating_duration_since(self.shown) >= NUMBERS_LIFE {
            return Err(NUMBERS_EXPIRED);
        }
        if front != Some(self.window) {
            return Err(WINDOW_CHANGED);
        }
        Ok(())
    }

    /// Number `n` checked against a fresh read of the same window: the same
    /// role and name, within 2 units of where it was numbered.
    pub fn pick(&self, n: u32, fresh: &ActiveControls) -> Result<Control, &'static str> {
        if fresh.window != self.window {
            return Err(WINDOW_CHANGED);
        }
        let b = self.badges.iter().find(|b| b.n == n).ok_or(NO_SUCH_NUMBER)?;
        // A name this long was cut ([`clean_name`]): two controls may differ
        // only past the cut, so it cannot say that this is the same control.
        if b.control.name.chars().count() >= MAX_NAME_CHARS {
            return Err(CONTROL_GONE);
        }
        let near = |a: [f64; 4], c: [f64; 4]| (0..4).all(|i| (a[i] - c[i]).abs() <= 2.0);
        fresh
            .controls
            .iter()
            .find(|c| c.role == b.control.role && c.name == b.control.name && near(c.rect, b.control.rect) && c.enabled)
            .cloned()
            .ok_or(CONTROL_GONE)
    }
}

/// A control's name as kept: one line, at most [`MAX_NAME_CHARS`].
pub fn clean_name(s: &str) -> String {
    // Invisible characters go before the spaces are collapsed (a " " plus a
    // zero-width character repeated would keep its spaces and push the words
    // after it past the cut).
    let visible: String = s
        .chars()
        .filter(|c| c.is_whitespace() || !(c.is_control() || crate::session::is_format_char(*c)))
        .collect();
    visible.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_NAME_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(role: &str, name: &str, x: f64, y: f64, w: f64, h: f64) -> Control {
        Control {
            role: role.into(),
            name: name.into(),
            rect: [x, y, w, h],
            enabled: true,
            content: false,
        }
    }

    fn window() -> Vec<Control> {
        vec![
            c("button", "Search", 600.0, 100.0, 80.0, 28.0),
            c("field", "Search box", 100.0, 100.0, 480.0, 28.0),
            c("button", "Send", 100.0, 400.0, 70.0, 28.0),
            c("button", "Send later", 180.0, 400.0, 100.0, 28.0),
            c("link", "Help", 700.0, 20.0, 40.0, 18.0),
            c("button", "Help", 700.0, 500.0, 60.0, 28.0),
            c("checkbox", "Keep me signed in", 100.0, 300.0, 160.0, 20.0),
        ]
    }

    #[test]
    fn one_exact_name_is_a_clear_match() {
        let w = window();
        assert_eq!(find(&w, "Search"), Found::One(w[0].clone()));
        assert_eq!(find(&w, "the search button"), Found::One(w[0].clone()));
        assert_eq!(find(&w, "  SEND "), Found::One(w[2].clone()), "an exact name wins over one that holds it");
        assert_eq!(find(&w, "send later"), Found::One(w[3].clone()));
        assert_eq!(find(&w, "the search box"), Found::One(w[1].clone()), "the kind word picks the field");
    }

    #[test]
    fn several_or_none_are_unclear() {
        let w = window();
        assert_eq!(find(&w, "Help"), Found::Unclear(2));
        assert_eq!(find(&w, "the Help link"), Found::One(w[4].clone()));
        assert_eq!(find(&w, "Delete"), Found::Unclear(0));
        assert_eq!(find(&w, ""), Found::Unclear(0));
        assert_eq!(find(&w, "the button"), Found::Unclear(0), "a kind word alone names nothing here");
        assert_eq!(find(&w, &"x".repeat(MAX_FIND_CHARS + 1)), Found::Unclear(0));
    }

    #[test]
    fn only_the_whole_name_matches() {
        // Review 6: "click save" must never press "Don't save", and "later"
        // is not "Send later": part of a name goes to the model.
        let mut w = window();
        w.push(c("button", "Don't save", 300.0, 300.0, 90.0, 30.0));
        assert_eq!(find(&w, "save"), Found::Unclear(0));
        assert_eq!(find(&w, "signed in"), Found::Unclear(0));
        assert_eq!(find(&w, "later"), Found::Unclear(0));
        assert_eq!(find(&w, "se"), Found::Unclear(0), "no partial words");
        assert_eq!(find(&w, "the keep me signed in check box"), Found::One(w[6].clone()));
        assert_eq!(find(&w, "don't save"), Found::One(w[7].clone()));
    }

    #[test]
    fn the_same_target_listed_twice_counts_once() {
        let mut w = window();
        // A split button and its main part, both named Save.
        w.push(c("button", "Save", 300.0, 200.0, 100.0, 30.0));
        w.push(c("button", "Save", 300.0, 200.0, 76.0, 30.0));
        assert_eq!(find(&w, "save"), Found::One(w[8].clone()), "the inner part, where a centre click lands");
    }

    #[test]
    fn punctuation_access_keys_and_ellipses_do_not_matter() {
        let w = vec![c("menuitem", "&Save As…", 10.0, 10.0, 90.0, 20.0)];
        assert_eq!(find(&w, "save as"), Found::One(w[0].clone()));
    }

    #[test]
    fn numbers_follow_reading_order_and_skip_what_a_click_would_miss() {
        let mut w = window();
        w.push(c("button", "", 900.0, 100.0, 30.0, 30.0)); // no name
        let mut off = c("button", "Disabled", 900.0, 200.0, 60.0, 28.0);
        off.enabled = false;
        w.push(off);
        w.push(c("button", "Far away", 3000.0, 100.0, 60.0, 28.0)); // other monitor
        w.push(c("group", "Toolbar", 0.0, 0.0, 1200.0, 60.0)); // not a control
        let b = number(&w, [0.0, 0.0, 1280.0, 800.0], 1.0);
        let names: Vec<&str> = b.iter().map(|b| b.control.name.as_str()).collect();
        assert_eq!(names, ["Help", "Search box", "Search", "Keep me signed in", "Send", "Send later", "Help"]);
        assert_eq!(b.iter().map(|b| b.n).collect::<Vec<_>>(), (1..=7).collect::<Vec<_>>());
    }

    #[test]
    fn a_badge_never_covers_a_control_or_another_badge() {
        // A dense toolbar: 30 buttons side by side, then a grid below.
        let mut w: Vec<Control> = (0..30).map(|i| c("button", &format!("Tool {i}"), 10.0 + i as f64 * 34.0, 40.0, 32.0, 24.0)).collect();
        for r in 0..8 {
            for col in 0..6 {
                w.push(c("cell", &format!("Cell {r} {col}"), 40.0 + col as f64 * 150.0, 200.0 + r as f64 * 60.0, 110.0, 30.0));
            }
        }
        let screen = [0.0, 0.0, 1280.0, 800.0];
        let b = number(&w, screen, 1.0);
        assert_eq!(b.len(), MAX_NUMBERS);
        for (i, x) in b.iter().enumerate() {
            for y in &b[i + 1..] {
                assert!((x.at[0] - y.at[0]).abs() >= BADGE_W || (x.at[1] - y.at[1]).abs() >= BADGE_H, "{x:?} overlaps {y:?}");
            }
            assert!(x.at[0] - BADGE_W / 2.0 >= 0.0 && x.at[1] - BADGE_H / 2.0 >= 0.0, "on screen");
        }
        // Grid cells have room beside them: their badges cover no control.
        for x in b.iter().filter(|b| b.control.role == "cell") {
            let (hw, hh) = (BADGE_W / 2.0, BADGE_H / 2.0);
            assert!(!w.iter().any(|r| x.at[0] + hw > r.rect[0]
                && x.at[0] - hw < r.rect[0] + r.rect[2]
                && x.at[1] + hh > r.rect[1]
                && x.at[1] - hh < r.rect[1] + r.rect[3]));
        }
    }

    #[test]
    fn at_twice_the_scale_badges_are_twice_as_big_and_still_never_overlap() {
        let w: Vec<Control> = (0..12).map(|i| c("button", &format!("Tool {i}"), 20.0 + i as f64 * 70.0, 200.0, 64.0, 48.0)).collect();
        let b = number(&w, [0.0, 0.0, 2560.0, 1600.0], 2.0);
        assert!(b.len() >= 6);
        for (i, x) in b.iter().enumerate() {
            for y in &b[i + 1..] {
                assert!((x.at[0] - y.at[0]).abs() >= 2.0 * BADGE_W || (x.at[1] - y.at[1]).abs() >= 2.0 * BADGE_H);
            }
        }
    }

    #[test]
    fn a_list_keeps_its_badges_on_one_side() {
        // A sidebar right of the list's first rows: the left side is taken
        // there, so the whole list numbers on its right, also below the sidebar.
        let mut w = vec![c("row", "Inbox", 10.0, 100.0, 180.0, 34.0), c("row", "Drafts", 10.0, 140.0, 180.0, 34.0)];
        w.extend((0..5).map(|i| c("row", &format!("Message {i}"), 200.0, 100.0 + i as f64 * 50.0, 600.0, 46.0)));
        let b = number(&w, [0.0, 0.0, 1280.0, 800.0], 1.0);
        let right: Vec<bool> = b.iter().filter(|b| b.control.name.starts_with("Message")).map(|b| b.at[0] > 800.0).collect();
        assert_eq!(right, [true; 5]);
    }

    #[test]
    fn a_region_smaller_than_one_badge_numbers_without_a_panic() {
        // G8: a 36 px tall window at 200% scale is shorter than a badge.
        let w = [c("button", "Play", 2.0, 4.0, 20.0, 20.0)];
        let _ = number(&w, [0.0, 0.0, 30.0, 36.0], 2.0);
        let _ = number(&w, [0.0, 0.0, 12.0, 12.0], 4.0);
    }

    #[test]
    fn a_control_under_a_smaller_one_gets_no_number() {
        // A row whose centre is on a button inside it: a click there presses the button.
        let w = vec![c("row", "Invoice March", 0.0, 100.0, 600.0, 40.0), c("button", "Open", 280.0, 105.0, 60.0, 30.0)];
        let b = number(&w, [0.0, 0.0, 1280.0, 800.0], 1.0);
        assert_eq!(b.iter().map(|b| b.control.name.as_str()).collect::<Vec<_>>(), ["Open"]);
    }

    #[test]
    fn a_pick_checks_time_window_and_the_control_again() {
        let w = window();
        let now = Instant::now();
        let n = Numbers {
            window: 7,
            shown: now,
            badges: number(&w, [0.0, 0.0, 1280.0, 800.0], 1.0),
        };
        assert_eq!(n.valid(now, Some(7)), Ok(()));
        assert_eq!(n.valid(now, Some(8)), Err(WINDOW_CHANGED));
        assert_eq!(n.valid(now, None), Err(WINDOW_CHANGED));
        assert_eq!(n.valid(now + NUMBERS_LIFE, Some(7)), Err(NUMBERS_EXPIRED));
        let fresh = ActiveControls {
            window: 7,
            controls: w.clone(),
            scale: 1.0,
        };
        let three = n.badges.iter().find(|b| b.n == 3).unwrap().control.clone();
        assert_eq!(n.pick(3, &fresh), Ok(three.clone()));
        assert_eq!(n.pick(99, &fresh), Err(NO_SUCH_NUMBER));
        let mut moved = fresh.clone();
        moved.controls.iter_mut().for_each(|c| c.rect[1] += 40.0);
        assert_eq!(n.pick(3, &moved), Err(CONTROL_GONE), "it moved: the number no longer names it");
        let mut renamed = fresh.clone();
        renamed.controls.iter_mut().filter(|c| c.name == three.name).for_each(|c| c.name = "Delete all".into());
        assert_eq!(n.pick(3, &renamed), Err(CONTROL_GONE));
        let other = ActiveControls {
            window: 8,
            controls: w,
            scale: 1.0,
        };
        assert_eq!(n.pick(3, &other), Err(WINDOW_CHANGED));
    }

    #[test]
    fn a_pick_whose_name_was_cut_is_refused() {
        // SOL-5: two controls that share their first 120 characters read the
        // same after the cut, so a fresh read cannot tell them apart.
        let long = "m".repeat(MAX_NAME_CHARS);
        let w = vec![c("button", &long, 10.0, 10.0, 80.0, 28.0), c("button", "Open", 200.0, 10.0, 60.0, 28.0)];
        let n = Numbers {
            window: 7,
            shown: Instant::now(),
            badges: number(&w, [0.0, 0.0, 1280.0, 800.0], 1.0),
        };
        let fresh = ActiveControls { window: 7, controls: w, scale: 1.0 };
        let (long_n, open_n) = (
            n.badges.iter().find(|b| b.control.name == long).unwrap().n,
            n.badges.iter().find(|b| b.control.name == "Open").unwrap().n,
        );
        assert_eq!(n.pick(long_n, &fresh), Err(CONTROL_GONE));
        assert!(n.pick(open_n, &fresh).is_ok());
    }

    #[test]
    fn offset_controls_are_numbered_in_one_stable_order_whatever_the_order_they_were_read_in() {
        // SOL-11: (100,0), (50,8) and (0,16) at scale 1: the first two share a
        // row, so do the last two, the first and last do not. A comparator that
        // chooses its axis pair by pair has a cycle there.
        let make = |order: [usize; 3]| {
            let all = [
                c("button", "Alpha", 100.0, 0.0, 40.0, 20.0),
                c("button", "Beta", 50.0, 8.0, 40.0, 20.0),
                c("button", "Gamma", 0.0, 16.0, 40.0, 20.0),
            ];
            let w: Vec<Control> = order.iter().map(|i| all[*i].clone()).collect();
            number(&w, [0.0, 0.0, 1280.0, 800.0], 1.0).into_iter().map(|b| b.control.name).collect::<Vec<_>>()
        };
        let want = ["Beta", "Alpha", "Gamma"];
        for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
            assert_eq!(make(order), want, "read in the order {order:?}");
        }
    }

    #[test]
    fn a_staggered_window_of_many_controls_never_makes_the_sort_panic() {
        // A diagonal ramp of controls 8 units apart in y and 50 in x, on
        // several columns, read in a scrambled order.
        let mut w = Vec::new();
        for i in 0..300u32 {
            let (col, k) = (i % 3, i / 3);
            w.push(c("button", &format!("B{i}"), 20.0 + 400.0 * col as f64 + 50.0 * (k % 7) as f64, 8.0 * k as f64, 40.0, 6.0));
        }
        w.sort_by_key(|c| c.name.bytes().map(|b| b as u32).sum::<u32>() % 17);
        let b = number(&w, [0.0, 0.0, 2000.0, 3000.0], 1.0);
        assert!(!b.is_empty());
        let again = number(&w.iter().rev().cloned().collect::<Vec<_>>(), [0.0, 0.0, 2000.0, 3000.0], 1.0);
        let names = |v: &[Badge]| v.iter().map(|b| b.control.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&b), names(&again), "the order does not depend on how the list was read");
    }

    #[test]
    fn names_are_kept_on_one_short_line() {
        assert_eq!(clean_name("  Send\n now\u{202e} "), "Send now");
        // G2: padding of " " and a zero-width character keeps no spaces.
        let padded = format!("Search{} Delete", " \u{200b}".repeat(200));
        assert_eq!(clean_name(&padded), "Search Delete");
        assert_eq!(clean_name(&"a".repeat(500)).chars().count(), MAX_NAME_CHARS);
    }
}
