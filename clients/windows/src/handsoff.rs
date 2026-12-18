//! Acting without the person's pointer in Drive mode, and the controls of
//! the window in front. Pure: the real backend (`win/handsoff.rs`,
//! `win/ax.rs`) reads these fields with UI Automation and hands them here,
//! so the rules are tested on any OS.
//!
//! A planned click is pressed through a pattern only when the pattern does
//! what that click would do: the control a real click lands on (the element
//! under the point, or the button, link, menu item, tab, row, cell, check
//! box or radio button around a text or an icon there, as `ax.at` names it
//! for the safety gate), enabled, not a password field, the point inside it,
//! in the app in front. A button, link or menu item is invoked; a check box
//! is toggled; a radio button, tab, list or tree item or cell is selected
//! (never invoked: invoking a list item opens it, a click only selects it).
//! Everything else is clicked for real, as before.
//!
//! Typed text sets the focused field's value only where that equals typing:
//! a plain one-line text field that is not read-only and not a password
//! field, holding nothing yet or exactly the text this client set in it
//! last, and text without control characters (a Tab or a Return moves focus
//! or submits, which setting a value never does).

use freefall_client_core::controls::{self, Control};

use crate::uia::{Patterns, UiaAct, control, role};

/// One element on the way up from the point a click lands on: the element
/// `ElementFromPoint` gives, then its ancestors, nearest first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HitElement {
    pub control_type: i32,
    /// UIA IsPassword; unreadable counts as true.
    pub is_password: bool,
    pub is_enabled: bool,
    /// BoundingRectangle `[x, y, w, h]` in screen pixels.
    pub rect: [f64; 4],
    pub patterns: Patterns,
}

/// Which element of `chain` a real click at `at` presses and the pattern
/// that does the same, or None to click for real. The element is the one
/// the safety gate named (`uia::focus_report`): a Text or Image inside a
/// pressable control (one level of wrapper allowed) counts as that control.
pub fn press(chain: &[HitElement], at: (f64, f64)) -> Option<(usize, UiaAct)> {
    use control::*;
    let pressable = |t: i32| {
        matches!(
            t,
            BUTTON | SPLIT_BUTTON | HYPERLINK | MENU_ITEM | TAB_ITEM | LIST_ITEM | TREE_ITEM | DATA_ITEM | CHECK_BOX | RADIO_BUTTON
        )
    };
    let first = chain.first()?;
    let i = if [TEXT, IMAGE].contains(&first.control_type) {
        1 + chain.get(1..)?.iter().take(2).position(|a| pressable(a.control_type))?
    } else {
        0
    };
    let e = &chain[i];
    // A password field anywhere on the way, a disabled control, a point
    // outside it: a real click, so nothing differs from what was checked.
    if chain[..=i].iter().any(|x| x.is_password) || !e.is_enabled {
        return None;
    }
    let r = e.rect;
    if !(at.0 >= r[0] && at.1 >= r[1] && at.0 < r[0] + r[2] && at.1 < r[1] + r[3]) {
        return None;
    }
    let p = e.patterns;
    let act = match e.control_type {
        BUTTON | HYPERLINK | MENU_ITEM if p.invoke => UiaAct::Invoke,
        // A toggle button with no Invoke: a click flips it.
        BUTTON if p.toggle => UiaAct::Toggle,
        CHECK_BOX if p.toggle => UiaAct::Toggle,
        RADIO_BUTTON | TAB_ITEM | LIST_ITEM | TREE_ITEM | DATA_ITEM if p.selection_item => UiaAct::Select,
        // A split button's halves do different things; a menu item that only
        // expands, a combo box, a slider: a real click.
        _ => return None,
    };
    Some((i, act))
}

/// The focused element, read just before a `type` line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FocusField {
    pub control_type: i32,
    /// Unreadable counts as true.
    pub is_password: bool,
    pub has_value: bool,
    /// ValuePattern.IsReadOnly; unreadable counts as true.
    pub read_only: bool,
    /// ValuePattern.Value (never read for a password field).
    pub current: Option<String>,
}

/// The longest value set by typing without the keyboard.
pub const MAX_SET_CHARS: usize = 2000;

/// SetValue with what the field will hold, when that equals typing `text`
/// into `f`; None to type for real. `last_set` is the value this client set
/// in this same element last (typing goes on at its end).
pub fn type_text(f: &FocusField, text: &str, last_set: Option<&str>) -> Option<UiaAct> {
    if f.control_type != control::EDIT || f.is_password || !f.has_value || f.read_only {
        return None;
    }
    if text.is_empty() || text.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return None;
    }
    let current = f.current.as_deref()?;
    if !(current.is_empty() || last_set == Some(current)) {
        return None; // the caret could be anywhere in text it did not set
    }
    let value = format!("{current}{text}");
    (value.chars().count() <= MAX_SET_CHARS).then_some(UiaAct::SetValue(value))
}

/// One element of the window in front as the controls read gives it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Listed {
    pub control_type: i32,
    pub name: String,
    /// `[x, y, w, h]` in screen pixels (global points: the client is
    /// per-monitor DPI aware).
    pub rect: [f64; 4],
    pub is_enabled: bool,
    /// Unreadable counts as true.
    pub is_password: bool,
    pub is_offscreen: bool,
    pub process_id: u32,
    pub children: Vec<Listed>,
}

/// The most controls one read keeps.
pub const MAX_CONTROLS: usize = 600;

/// The named controls of `root` the local target check and the numbers
/// choose from: an element of one of `pids` (the window's app; a Store
/// app's frame and content), on screen, with a role a click can choose.
/// A password field and everything under it, another process's subtree and
/// an offscreen subtree are left out whole. Never a value.
pub fn list(root: &Listed, pids: &[u32]) -> Vec<Control> {
    fn walk(e: &Listed, pids: &[u32], out: &mut Vec<Control>) {
        if out.len() >= MAX_CONTROLS || e.is_password || e.is_offscreen || !pids.contains(&e.process_id) {
            return;
        }
        let r = role(e.control_type);
        let name = controls::clean_name(&e.name);
        if controls::ROLES.contains(&r) && !name.is_empty() && e.rect[2] > 0.0 && e.rect[3] > 0.0 {
            out.push(Control {
                role: r.to_string(),
                name,
                rect: e.rect,
                enabled: e.is_enabled,
            });
        }
        for c in &e.children {
            walk(c, pids, out);
        }
    }
    let mut out = Vec::new();
    walk(root, pids, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use control::*;

    fn hit(control_type: i32, rect: [f64; 4], p: Patterns) -> HitElement {
        HitElement {
            control_type,
            is_password: false,
            is_enabled: true,
            rect,
            patterns: p,
        }
    }
    const R: [f64; 4] = [100.0, 100.0, 80.0, 30.0];
    const AT: (f64, f64) = (140.0, 115.0);
    fn invoke() -> Patterns {
        Patterns { invoke: true, ..Default::default() }
    }
    fn toggle() -> Patterns {
        Patterns { toggle: true, ..Default::default() }
    }
    fn select() -> Patterns {
        Patterns { selection_item: true, ..Default::default() }
    }

    #[test]
    fn a_button_link_or_menu_item_is_invoked_like_a_click() {
        for t in [BUTTON, HYPERLINK, MENU_ITEM] {
            assert_eq!(press(&[hit(t, R, invoke())], AT), Some((0, UiaAct::Invoke)));
        }
        assert_eq!(press(&[hit(BUTTON, R, toggle())], AT), Some((0, UiaAct::Toggle)), "a toggle button");
        assert_eq!(press(&[hit(CHECK_BOX, R, toggle())], AT), Some((0, UiaAct::Toggle)));
    }

    #[test]
    fn rows_cells_tabs_and_radios_are_selected_never_invoked() {
        // Invoking a file in Explorer opens it; a single click only selects it.
        let both = Patterns { invoke: true, selection_item: true, ..Default::default() };
        for t in [LIST_ITEM, TREE_ITEM, DATA_ITEM, TAB_ITEM, RADIO_BUTTON] {
            assert_eq!(press(&[hit(t, R, both)], AT), Some((0, UiaAct::Select)), "{t}");
            assert_eq!(press(&[hit(t, R, select())], AT), Some((0, UiaAct::Select)), "{t}");
            assert_eq!(press(&[hit(t, R, invoke())], AT), None, "{t}: no Select, a real click");
        }
    }

    #[test]
    fn text_or_an_icon_inside_a_control_presses_that_control_as_the_gate_named_it() {
        let label = hit(TEXT, [110.0, 105.0, 40.0, 20.0], Patterns::default());
        let button = hit(BUTTON, R, invoke());
        assert_eq!(press(&[label.clone(), button.clone()], AT), Some((1, UiaAct::Invoke)));
        let wrapper = hit(50026, R, Patterns::default()); // a group between them
        assert_eq!(press(&[label.clone(), wrapper.clone(), button.clone()], AT), Some((2, UiaAct::Invoke)));
        // Two wrappers: the gate did not name the button, so neither do we.
        assert_eq!(press(&[label.clone(), wrapper.clone(), wrapper, button], AT), None);
        assert_eq!(press(&[label], AT), None, "bare text: a real click");
    }

    #[test]
    fn anything_unsure_is_a_real_click() {
        assert_eq!(press(&[], AT), None);
        let mut off = hit(BUTTON, R, invoke());
        off.is_enabled = false;
        assert_eq!(press(&[off], AT), None, "disabled");
        let mut pw = hit(EDIT, R, Patterns::default());
        pw.is_password = true;
        assert_eq!(press(&[pw], AT), None);
        assert_eq!(press(&[hit(BUTTON, R, invoke())], (99.0, 115.0)), None, "the point is outside it");
        assert_eq!(press(&[hit(SPLIT_BUTTON, R, invoke())], AT), None, "a split button's halves differ");
        assert_eq!(press(&[hit(EDIT, R, Patterns { value: true, ..Default::default() })], AT), None, "a field: focus by click");
        assert_eq!(press(&[hit(COMBO_BOX, R, invoke())], AT), None);
        assert_eq!(press(&[hit(BUTTON, R, Patterns { expand_collapse: true, ..Default::default() })], AT), None);
        assert_eq!(press(&[hit(MENU_ITEM, R, Patterns { default_action: true, ..Default::default() })], AT), None);
        let mut secret_inside = hit(TEXT, R, Patterns::default());
        secret_inside.is_password = true;
        assert_eq!(press(&[secret_inside, hit(BUTTON, R, invoke())], AT), None);
    }

    fn field(current: &str) -> FocusField {
        FocusField {
            control_type: EDIT,
            is_password: false,
            has_value: true,
            read_only: false,
            current: Some(current.into()),
        }
    }

    #[test]
    fn typing_sets_the_value_only_where_that_equals_typing() {
        assert_eq!(type_text(&field(""), "hello", None), Some(UiaAct::SetValue("hello".into())));
        // Typing goes on where this client left it.
        assert_eq!(type_text(&field("hello"), " world", Some("hello")), Some(UiaAct::SetValue("hello world".into())));
        // Text it did not set: the caret could be anywhere, type for real.
        assert_eq!(type_text(&field("draft"), "x", None), None);
        assert_eq!(type_text(&field("draft"), "x", Some("other")), None);
        // A Return submits, a Tab moves on: setting a value does neither.
        assert_eq!(type_text(&field(""), "hi\n", None), None);
        assert_eq!(type_text(&field(""), "a\tb", None), None);
        assert_eq!(type_text(&field(""), "a\u{2028}b", None), None);
        assert_eq!(type_text(&field(""), "", None), None);
        assert_eq!(type_text(&field(""), &"a".repeat(MAX_SET_CHARS + 1), None), None);
    }

    #[test]
    fn password_read_only_and_non_fields_are_typed_for_real() {
        let mut pw = field("");
        pw.is_password = true;
        assert_eq!(type_text(&pw, "secret", None), None);
        let mut ro = field("");
        ro.read_only = true;
        assert_eq!(type_text(&ro, "x", None), None);
        let mut doc = field("");
        doc.control_type = DOCUMENT; // a page or a rich editor: keys
        assert_eq!(type_text(&doc, "x", None), None);
        let mut no_value = field("");
        no_value.has_value = false;
        assert_eq!(type_text(&no_value, "x", None), None);
        let mut unread = field("");
        unread.current = None;
        assert_eq!(type_text(&unread, "x", None), None);
    }

    #[test]
    fn the_controls_list_leaves_out_secrets_other_processes_and_hidden_parts() {
        let el = |t: i32, name: &str, pid: u32| Listed {
            control_type: t,
            name: name.into(),
            rect: [0.0, 0.0, 50.0, 20.0],
            is_enabled: true,
            process_id: pid,
            ..Default::default()
        };
        let mut pw = el(EDIT, "Password", 7);
        pw.is_password = true;
        pw.children = vec![el(BUTTON, "Show password", 7)];
        let mut hidden = el(50033, "Hidden pane", 7);
        hidden.is_offscreen = true;
        hidden.children = vec![el(BUTTON, "Hidden button", 7)];
        let mut other = el(50033, "Embedded", 9);
        other.children = vec![el(BUTTON, "Other app's button", 9)];
        let mut root = el(WINDOW, "Sign in", 7);
        root.children = vec![
            el(BUTTON, "Sign in", 7),
            el(EDIT, "User name", 7),
            pw,
            hidden,
            other,
            el(TEXT, "Welcome back", 7),
            el(BUTTON, "", 7),
            el(HYPERLINK, "Forgot  password?\n", 7),
        ];
        let got: Vec<(String, String)> = list(&root, &[7]).into_iter().map(|c| (c.role, c.name)).collect();
        assert_eq!(
            got,
            [
                ("button".to_string(), "Sign in".to_string()),
                ("field".into(), "User name".into()),
                ("link".into(), "Forgot password?".into())
            ]
        );
        assert_eq!(list(&root, &[7, 9]).len(), 4, "a Store app's content process is listed too");
    }
}
