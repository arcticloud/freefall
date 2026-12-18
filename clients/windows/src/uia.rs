//! UI Automation elements to the core's normalized accessibility nodes. Pure:
//! the real backend reads these fields with IUIAutomation (cached properties,
//! a cache request scoped to the target's top-level windows) and hands them
//! here, so the mapping and the privacy rules are tested on any OS.

use freefall_client_core::backend::{
    AxAction, FOCUS_CONTEXT_CHARS, FOCUS_NAME_CHARS, FOCUS_PROGRAM_CHARS, Focused, SECURE_ROLE,
};
use freefall_client_core::privacy::{AxNode, TargetBinding};
use freefall_client_core::protocol::AxElement;

/// UIA_*ControlTypeId values.
pub mod control {
    pub const BUTTON: i32 = 50000;
    pub const CHECK_BOX: i32 = 50002;
    pub const COMBO_BOX: i32 = 50003;
    pub const EDIT: i32 = 50004;
    pub const HYPERLINK: i32 = 50005;
    pub const IMAGE: i32 = 50006;
    pub const LIST_ITEM: i32 = 50007;
    pub const MENU_ITEM: i32 = 50011;
    pub const RADIO_BUTTON: i32 = 50013;
    pub const SLIDER: i32 = 50015;
    pub const SPINNER: i32 = 50016;
    pub const TAB_ITEM: i32 = 50019;
    pub const TEXT: i32 = 50020;
    pub const TREE_ITEM: i32 = 50024;
    pub const DATA_ITEM: i32 = 50029;
    pub const DOCUMENT: i32 = 50030;
    pub const SPLIT_BUTTON: i32 = 50031;
    pub const WINDOW: i32 = 50032;
}

pub fn role(control_type: i32) -> &'static str {
    use control::*;
    match control_type {
        BUTTON | SPLIT_BUTTON => "button",
        EDIT => "field",
        DOCUMENT => "document", // a whole page or document: not a text field for the focus floor
        HYPERLINK => "link",
        TAB_ITEM => "tab",
        MENU_ITEM => "menuitem",
        DATA_ITEM => "cell",
        LIST_ITEM | TREE_ITEM => "row",
        CHECK_BOX => "checkbox",
        RADIO_BUTTON => "radio",
        COMBO_BOX => "combobox",
        SLIDER | SPINNER => "slider",
        TEXT => "text",
        IMAGE => "image",
        WINDOW => "window",
        _ => "group",
    }
}

/// UIA_*PropertyId values the backend's one cache request holds. The value
/// (ValuePattern.Value) is deliberately not cached: it is read afterwards for
/// text fields only, and never for a password field or anything under it.
pub mod property {
    pub const BOUNDING_RECTANGLE: i32 = 30001;
    pub const PROCESS_ID: i32 = 30002;
    pub const CONTROL_TYPE: i32 = 30003;
    pub const NAME: i32 = 30005;
    pub const IS_ENABLED: i32 = 30010;
    pub const AUTOMATION_ID: i32 = 30011;
    pub const HELP_TEXT: i32 = 30013;
    pub const IS_PASSWORD: i32 = 30019;

    pub const CACHED: [i32; 8] = [
        BOUNDING_RECTANGLE,
        PROCESS_ID,
        CONTROL_TYPE,
        NAME,
        IS_ENABLED,
        AUTOMATION_ID,
        HELP_TEXT,
        IS_PASSWORD,
    ];
}

/// Longest field value put in an element table.
pub const MAX_VALUE_CHARS: usize = 200;

/// Is the value of this element read for the table? Text fields and combo
/// boxes only, never a password field, never anything under one.
pub fn reads_value(control_type: i32, is_password: bool, under_password: bool) -> bool {
    !is_password && !under_password && matches!(control_type, control::EDIT | control::COMBO_BOX)
}

/// A field value as the table holds it: at most MAX_VALUE_CHARS characters.
pub fn clip_value(v: &str) -> String {
    v.chars().take(MAX_VALUE_CHARS).collect()
}

/// The control patterns an element supports, asked at act time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Patterns {
    pub invoke: bool,
    pub toggle: bool,
    pub selection_item: bool,
    pub expand_collapse: bool,
    pub value: bool,
    /// LegacyIAccessiblePattern: classic Win32 controls that offer none of
    /// the patterns above still have a default action (from public #75).
    pub default_action: bool,
}

/// The UIA properties the backend caches for each element.
#[derive(Debug, Clone, Default)]
pub struct UiaElement {
    /// Index of the live IUIAutomationElement in the backend's store.
    pub handle: usize,
    pub patterns: Patterns,
    pub control_type: i32,
    pub name: String,
    pub automation_id: String,
    pub help_text: String,
    /// ValuePattern.Value; never read for password fields.
    pub value: Option<String>,
    pub is_enabled: bool,
    /// UIA_IsPasswordPropertyId.
    pub is_password: bool,
    pub process_id: u32,
    /// BoundingRectangle mapped to frame pixels by the backend.
    pub rect: [i64; 4],
    pub children: Vec<UiaElement>,
}

fn non_empty(s: &str) -> Option<String> {
    (!s.trim().is_empty()).then(|| s.to_string())
}

/// `start_time` answers the start time of a pid (GetProcessTimes), so each
/// node carries the app instance it belongs to and the core can drop nodes
/// of any other process.
pub fn to_ax(e: &UiaElement, start_time: &dyn Fn(u32) -> Option<u64>) -> AxNode {
    AxNode {
        role: role(e.control_type).to_string(),
        title: non_empty(&e.name),
        label: non_empty(&e.help_text),
        placeholder: None,
        id: non_empty(&e.automation_id),
        value: if e.is_password { None } else { e.value.clone() },
        enabled: e.is_enabled,
        secure: e.is_password,
        owner: start_time(e.process_id).map(|start_time| TargetBinding {
            pid: e.process_id,
            start_time,
        }),
        rect: e.rect,
        children: if e.is_password {
            Vec::new()
        } else {
            e.children.iter().map(|c| to_ax(c, start_time)).collect()
        },
    }
}

/// A BoundingRectangle (`[left, top, width, height]` in screen pixels) to
/// pixels of the frame that shows `region` (global points; on Windows the
/// client is per-monitor DPI aware, so points are physical pixels) at `frame`.
pub fn frame_rect(screen: [f64; 4], region: [f64; 4], frame: [u32; 2]) -> [i64; 4] {
    let sx = frame[0] as f64 / region[2];
    let sy = frame[1] as f64 / region[3];
    [
        ((screen[0] - region[0]) * sx).round() as i64,
        ((screen[1] - region[1]) * sy).round() as i64,
        (screen[2] * sx).round() as i64,
        (screen[3] * sy).round() as i64,
    ]
}

/// The live element the session picked from the table: walked with the same
/// rules as the table (other processes and password subtrees skipped), same
/// role and names, rect within a pixel. None when it is gone.
pub fn locate<'a>(
    roots: &'a [UiaElement],
    el: &AxElement,
    start_time: &dyn Fn(u32) -> Option<u64>,
    target: TargetBinding,
) -> Option<&'a UiaElement> {
    fn walk<'a>(
        e: &'a UiaElement,
        el: &AxElement,
        start_time: &dyn Fn(u32) -> Option<u64>,
        target: TargetBinding,
    ) -> Option<&'a UiaElement> {
        if e.is_password || start_time(e.process_id) != Some(target.start_time) || e.process_id != target.pid {
            return None;
        }
        let n = to_ax(
            &UiaElement {
                children: Vec::new(),
                ..e.clone()
            },
            start_time,
        );
        let close = |a: i64, b: i64| (a - b).abs() <= 1;
        if n.role == el.role
            && (n.title.as_ref(), n.label.as_ref(), n.id.as_ref())
                == (el.title.as_ref(), el.label.as_ref(), el.id.as_ref())
            && close(n.rect[0], el.x)
            && close(n.rect[1], el.y)
            && close(n.rect[2], el.w)
            && close(n.rect[3], el.h)
        {
            return Some(e);
        }
        e.children.iter().find_map(|c| walk(c, el, start_time, target))
    }
    roots.iter().find_map(|r| walk(r, el, start_time, target))
}

/// What the backend does through UI Automation for one action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiaAct {
    Invoke,
    Toggle,
    Select,
    Expand,
    /// LegacyIAccessiblePattern.DoDefaultAction: the last press fallback.
    DefaultAction,
    Focus,
    /// ValuePattern.SetValue with the whole new value.
    SetValue(String),
}

impl UiaAct {
    /// `observed.via` for the result.
    pub fn via(&self) -> &'static str {
        match self {
            UiaAct::Invoke | UiaAct::Toggle | UiaAct::Select | UiaAct::Expand | UiaAct::DefaultAction => "ax-press",
            UiaAct::Focus => "ax-focus",
            UiaAct::SetValue(_) => "ax-value",
        }
    }
}

/// Pick the pattern for an action, without the pointer. `current` is the
/// field's ValuePattern.Value read just before (never for a password field);
/// typed text is appended to it. `background` is the session mode: in
/// Background mode the client must not steal foreground focus (#747), so
/// actions whose whole point is focusing are refused with a recoverable
/// `background_focus` error the planner can work around (invoke by
/// coordinate, or switch modes). Invoke/SetValue still run: refusing
/// them would break background element work entirely, and whether the
/// target window incidentally activates is the app's doing, reported
/// honestly in the issue thread for the maintainer's call.
pub fn plan_act(e: &UiaElement, action: &AxAction, current: Option<&str>, background: bool) -> Result<UiaAct, String> {
    if e.is_password {
        return Err("bad_command: secure text fields are never read or typed by element".into());
    }
    if background {
        let wants_focus = match action {
            AxAction::Focus => true,
            // Press on a field plans to Focus (below): same refusal.
            AxAction::Press => matches!(role(e.control_type), "field" | "combobox" | "document"),
            AxAction::Insert(_) => false,
        };
        if wants_focus {
            return Err("background_focus: focusing would steal the foreground in Background mode; use coordinates or Drive mode".into());
        }
    }
    let p = e.patterns;
    let field = matches!(role(e.control_type), "field" | "combobox" | "document");
    Ok(match action {
        AxAction::Focus => UiaAct::Focus,
        AxAction::Press if p.invoke => UiaAct::Invoke,
        AxAction::Press if p.toggle => UiaAct::Toggle,
        AxAction::Press if p.selection_item => UiaAct::Select,
        AxAction::Press if p.expand_collapse => UiaAct::Expand,
        // "press #N" on a text field focuses it (the planner prompt says so).
        AxAction::Press if field => UiaAct::Focus,
        // Only when no modern pattern is there: one action, chosen here, never a try-and-fall-through.
        AxAction::Press if p.default_action => UiaAct::DefaultAction,
        AxAction::Press => return Err("bad_command: element has no press action".into()),
        AxAction::Insert(text) if p.value => {
            let current = current.ok_or("bad_command: could not read the current field value")?;
            UiaAct::SetValue(format!("{current}{text}"))
        }
        AxAction::Insert(_) => return Err("bad_command: element takes no text".into()),
    })
}

/// An ancestor of the focused element, nearest first, as `focus_report`
/// reads it. `texts` (its Text controls' names, never under a password
/// field) is read for a dialog only.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FocusAncestor {
    pub control_type: i32,
    pub name: String,
    /// UIA IsDialog, or the classic dialog class `#32770`.
    pub dialog: bool,
    pub texts: Vec<String>,
}

/// How far up the focused element's ancestors are read.
pub const FOCUS_ANCESTORS: usize = 12;

/// How many text nodes of a dialog are read; one more than this is seen, to
/// know there were more.
pub const FOCUS_DIALOG_TEXTS: usize = 40;

/// `client.state.ax_focus` for the focused element: its role (a password
/// field as `SECURE_ROLE`), its name (name, help text, else the nearest
/// named ancestor below its window, marked `named_by`) and the text of the
/// dialog it sits in. A Text or Image inside a button, link, menu item, tab,
/// row, cell, check box or radio button (one level of wrapper allowed) is
/// reported as that control. Never a value: nothing here has one.
pub fn focus_report(
    control_type: i32,
    is_password: bool,
    name: &str,
    help: &str,
    ancestors: &[FocusAncestor],
) -> Focused {
    use control::*;
    // One line without control or invisible format characters, as the brain
    // reads it, and only then cut: cutting first would let a name padded with
    // zero-width characters shrink to its first word once they are removed.
    let clean = |s: &str| -> String {
        // Invisible characters go before the spaces are collapsed: padding
        // made of " " and a zero-width character would otherwise keep its
        // spaces and push the words after it past the cut.
        let visible: String = s
            .chars()
            .filter(|c| c.is_whitespace() || !(c.is_control() || freefall_client_core::session::is_format_char(*c)))
            .collect();
        visible.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let clip = |s: &str, n: usize| -> String { clean(s).chars().take(n).collect() };
    let pressable = |t: i32| {
        matches!(
            t,
            BUTTON
                | SPLIT_BUTTON
                | HYPERLINK
                | MENU_ITEM
                | TAB_ITEM
                | LIST_ITEM
                | TREE_ITEM
                | DATA_ITEM
                | CHECK_BOX
                | RADIO_BUTTON
        )
    };
    let up = [TEXT, IMAGE]
        .contains(&control_type)
        .then(|| ancestors.iter().take(2).position(|a| pressable(a.control_type)))
        .flatten();
    let (control_type, names, rest) = match up {
        Some(i) => (
            ancestors[i].control_type,
            [ancestors[i].name.as_str(), name, help],
            &ancestors[i + 1..],
        ),
        None => (control_type, [name, help, ""], ancestors),
    };
    let own = names.into_iter().find(|s| !s.trim().is_empty());
    let mut title = own.map(|s| clip(s, FOCUS_NAME_CHARS)).unwrap_or_default();
    // The name was longer than what is sent: it cannot say which control this is.
    let mut named_by = own.filter(|s| clean(s).chars().count() > FOCUS_NAME_CHARS).map(|_| "cut");
    for a in rest.iter().take(FOCUS_ANCESTORS) {
        if title.is_empty() && a.control_type != WINDOW && !a.name.trim().is_empty() {
            title = clip(&a.name, FOCUS_NAME_CHARS);
            named_by = Some("ancestor");
        }
    }
    let mut context = None;
    let mut context_cut = false;
    for a in ancestors.iter().take(FOCUS_ANCESTORS) {
        if context.is_none() && a.dialog {
            let mut parts: Vec<String> = Vec::new();
            // Text the brain would not see: more nodes than were read, or
            // text longer than what is sent. Whatever the cut text was made
            // of, the dialog is then marked as not read in full.
            // A dialog with no text of its own (only its title) may warn in
            // something that is not text: not read in full either.
            let named_texts = a.texts.iter().filter(|t| !t.trim().is_empty()).count();
            context_cut = a.texts.len() > FOCUS_DIALOG_TEXTS || named_texts == 0;
            for t in std::iter::once(&a.name).chain(a.texts.iter().take(FOCUS_DIALOG_TEXTS)) {
                context_cut |= clean(t).chars().count() > FOCUS_CONTEXT_CHARS;
                let t = clip(t, FOCUS_CONTEXT_CHARS);
                if !t.is_empty() && !parts.contains(&t) {
                    parts.push(t);
                }
            }
            let joined = parts.join(" ");
            context_cut |= joined.chars().count() > FOCUS_CONTEXT_CHARS;
            context = Some(clip(&joined, FOCUS_CONTEXT_CHARS)).filter(|c| !c.is_empty());
        }
    }
    Focused {
        role: if is_password {
            SECURE_ROLE.to_string()
        } else {
            role(control_type).to_string()
        },
        title,
        context,
        program: None,
        named_by,
        context_cut,
    }
}

/// A bound report may name only the verified element's process. The
/// foreground window or the window at the point can belong to another app.
pub fn focus_program(
    target: Option<TargetBinding>,
    image: Option<String>,
    window_image: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let image = if target.is_some() {
        image
    } else {
        image.or_else(window_image)
    };
    image.as_deref().and_then(program_name)
}

/// `ax_focus.program`: the file name of the program the focused element
/// belongs to, from its image path (`C:\...\WindowsTerminal.exe` ->
/// `WindowsTerminal.exe`), so the brain can ask before a Return into a
/// terminal. Never the path, which can name the user. None when empty;
/// at most [`FOCUS_PROGRAM_CHARS`] characters, no control characters.
pub fn program_name(image_path: &str) -> Option<String> {
    let name = image_path.rsplit(['\\', '/']).next().unwrap_or("").trim();
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(FOCUS_PROGRAM_CHARS)
        .collect();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use freefall_client_core::privacy::element_table;

    #[test]
    fn a_bound_report_never_looks_up_another_windows_program() {
        let target = Some(TargetBinding { pid: 7, start_time: 5 });
        let fallback = || Some(String::from(r"C:\Programs\Other.exe"));
        let bound = Some(String::from(r"C:\Windows\System32\conhost.exe"));
        assert_eq!(focus_program(target, bound, fallback).as_deref(), Some("conhost.exe"));
        assert_eq!(focus_program(target, None, || panic!("read outside the target")), None);
        assert_eq!(focus_program(None, None, fallback).as_deref(), Some("Other.exe"));
    }

    #[test]
    fn focus_program_is_the_file_name_only() {
        assert_eq!(
            program_name(r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.21\WindowsTerminal.exe").as_deref(),
            Some("WindowsTerminal.exe")
        );
        assert_eq!(
            program_name(r"C:\Windows\System32\conhost.exe").as_deref(),
            Some("conhost.exe")
        );
        assert_eq!(program_name("pwsh.exe").as_deref(), Some("pwsh.exe"));
        assert_eq!(program_name(r"C:\Users\me\"), None);
        assert_eq!(program_name(""), None);
        let long = format!(r"C:\x\{}.exe", "a".repeat(200));
        assert_eq!(program_name(&long).unwrap().chars().count(), FOCUS_PROGRAM_CHARS);
        assert_eq!(program_name("a\u{7}b.exe").as_deref(), Some("ab.exe"));
        // focus_report leaves it to the backend, which knows the process.
        assert_eq!(focus_report(control::TEXT, false, "PowerShell", "", &[]).program, None);
    }

    #[test]
    fn a_name_cut_to_fit_says_so_and_invisible_padding_cannot_hide_the_tail() {
        // SOL2-3: "Search", 114 zero-width spaces, "Delete". Cut at 100
        // characters first and cleaned after, that read as "Search".
        let padded = format!("Search{}Delete", "\u{200b}".repeat(114));
        let f = focus_report(control::BUTTON, false, &padded, "", &[]);
        assert_eq!((f.title.as_str(), f.named_by), ("SearchDelete", None), "cleaned first: the tail stays");
        // A name longer than what is sent is marked, so nothing matches it.
        let long = format!("Move this message to the folder named {}", "x".repeat(120));
        let f = focus_report(control::BUTTON, false, &long, "", &[]);
        assert_eq!((f.title.chars().count(), f.named_by), (FOCUS_NAME_CHARS, Some("cut")));
        let f = focus_report(control::BUTTON, false, &format!("A{}B{}", "\u{200b}".repeat(10), "y".repeat(200)), "", &[]);
        assert_eq!(f.named_by, Some("cut"));
        assert_eq!(focus_report(control::BUTTON, false, "Send", "", &[]).named_by, None);
    }

    #[test]
    fn padding_of_spaces_and_zero_width_characters_cannot_push_the_warning_out_of_the_cut() {
        // G2: " \u{200b}" repeated keeps its spaces when the invisible
        // character is removed after the spaces were collapsed.
        let pad = " \u{200b}".repeat(294);
        let warning = format!("Notice{pad} This will erase everything on the drive.");
        let dialog = FocusAncestor { control_type: control::WINDOW, name: String::new(), texts: vec![warning], dialog: true };
        let f = focus_report(control::BUTTON, false, "Continue", "", &[dialog]);
        let context = f.context.unwrap_or_default();
        assert!(context.contains("erase everything"), "{context:?}");
        let name = format!("Save{} Delete", " \u{200b}".repeat(116));
        let f = focus_report(control::BUTTON, false, &name, "", &[]);
        assert_eq!(f.title, "Save Delete");
    }

    fn dialog_with(texts: Vec<String>) -> FocusAncestor {
        FocusAncestor { control_type: control::WINDOW, name: String::new(), texts, dialog: true }
    }

    #[test]
    fn text_of_a_dialog_that_was_cut_says_so_whatever_the_cut_text_was_made_of() {
        // G2-2: padding of Unicode tag characters (format characters) goes
        // with them, and padding of private-use characters, which the brain
        // may strip later, still leaves a text longer than what is sent.
        let tags = format!("Notice{} This will erase everything on the drive.", "\u{e0020}".repeat(294));
        let f = focus_report(control::BUTTON, false, "Continue", "", &[dialog_with(vec![tags])]);
        assert!(f.context.as_deref().unwrap_or("").contains("erase everything"), "{:?}", f.context);
        assert!(!f.context_cut);
        let private = format!("Notice{} This will erase everything on the drive.", "\u{e000}".repeat(294));
        let f = focus_report(control::BUTTON, false, "Continue", "", &[dialog_with(vec![private])]);
        assert!(f.context_cut, "the warning past the cut must be marked as cut: {:?}", f.context);
        // More text nodes than were read, or the whole text longer than what is sent.
        let many: Vec<String> = (0..=FOCUS_DIALOG_TEXTS).map(|i| format!("Line {i}")).collect();
        assert!(focus_report(control::BUTTON, false, "OK", "", &[dialog_with(many)]).context_cut);
        let long = vec!["a".repeat(200), "b".repeat(200)];
        assert!(focus_report(control::BUTTON, false, "OK", "", &[dialog_with(long)]).context_cut);
        let few: Vec<String> = (0..FOCUS_DIALOG_TEXTS).map(|i| format!("{i}")).collect();
        assert!(!focus_report(control::BUTTON, false, "OK", "", &[dialog_with(few)]).context_cut);
        let short = dialog_with(vec!["Delete 3 files permanently?".into()]);
        assert!(!focus_report(control::BUTTON, false, "OK", "", &[short]).context_cut);
        // Empty text nodes still fill the read slots: more nodes than were
        // read is cut, and a dialog with no named text at all is cut too.
        let blanks: Vec<String> = (0..=FOCUS_DIALOG_TEXTS).map(|_| String::new()).collect();
        assert!(focus_report(control::BUTTON, false, "OK", "", &[dialog_with(blanks)]).context_cut);
        let no_text: Vec<String> = (0..FOCUS_DIALOG_TEXTS).map(|_| String::new()).collect();
        assert!(focus_report(control::BUTTON, false, "OK", "", &[dialog_with(no_text)]).context_cut);
    }

    #[test]
    fn focus_is_named_by_itself_its_ancestor_and_its_dialog() {
        let field = focus_report(control::EDIT, false, "Name", "", &[]);
        assert_eq!(
            (field.role.as_str(), field.title.as_str(), field.context),
            ("field", "Name", None)
        );
        // A password field: reported as one, by its name only.
        let secret = focus_report(control::EDIT, true, "Password", "", &[]);
        assert_eq!((secret.role.as_str(), secret.title.as_str()), (SECURE_ROLE, "Password"));
        // Unnamed: help text, then the nearest named ancestor (not the window).
        assert_eq!(
            focus_report(control::BUTTON, false, " ", "Send now", &[]).title,
            "Send now"
        );
        let window = FocusAncestor {
            control_type: control::WINDOW,
            name: "Report.docx - Word".into(),
            ..Default::default()
        };
        assert_eq!(
            focus_report(control::BUTTON, false, "", "", std::slice::from_ref(&window)).title,
            ""
        );
        let group = FocusAncestor {
            control_type: 50026,
            name: "Reply   box".into(),
            ..Default::default()
        };
        assert_eq!(
            focus_report(control::EDIT, false, "", "", &[group, window]).title,
            "Reply box"
        );
        // The dialog around it, title first, each text once.
        let dialog = FocusAncestor {
            control_type: control::WINDOW,
            name: "Delete report?".into(),
            dialog: true,
            texts: vec!["This cannot be undone.".into(), "Delete report?".into()],
        };
        let ok = focus_report(control::BUTTON, false, "OK", "", &[dialog]);
        assert_eq!(ok.context.as_deref(), Some("Delete report? This cannot be undone."));
        let long = focus_report(control::BUTTON, false, &"x".repeat(500), "", &[]);
        assert_eq!(long.title.chars().count(), FOCUS_NAME_CHARS);
    }

    #[test]
    fn a_name_from_an_ancestor_says_so_and_a_label_inside_a_control_is_the_control() {
        // B2 review, N2: the brain reads a name the element does not own as
        // "the target is unknown".
        let pane = FocusAncestor {
            control_type: 50033,
            name: "Main content".into(),
            ..Default::default()
        };
        let own = focus_report(control::BUTTON, false, "Send", "", std::slice::from_ref(&pane));
        assert_eq!((own.title.as_str(), own.named_by), ("Send", None));
        let borrowed = focus_report(control::BUTTON, false, "", "", std::slice::from_ref(&pane));
        assert_eq!(
            (borrowed.title.as_str(), borrowed.named_by),
            ("Main content", Some("ancestor"))
        );
        // A link's text or a button's icon under the point is that control.
        let link = FocusAncestor {
            control_type: control::HYPERLINK,
            name: "Pay now".into(),
            ..Default::default()
        };
        let text = focus_report(control::TEXT, false, "Pay", "", &[link.clone(), pane.clone()]);
        assert_eq!(
            (text.role.as_str(), text.title.as_str(), text.named_by),
            ("link", "Pay now", None)
        );
        let unnamed = FocusAncestor {
            control_type: control::BUTTON,
            ..Default::default()
        };
        let icon = focus_report(control::IMAGE, false, "Send", "", &[pane.clone(), unnamed]);
        assert_eq!(
            (icon.role.as_str(), icon.title.as_str(), icon.named_by),
            ("button", "Send", None)
        );
        // Text in a pane stays text.
        let label = focus_report(control::TEXT, false, "Hello", "", std::slice::from_ref(&pane));
        assert_eq!((label.role.as_str(), label.named_by), ("text", None));
    }

    #[test]
    fn a_document_is_not_a_text_field() {
        // The brain treats "field" as a text field that keeps focus; a
        // Document is a whole web page or document.
        assert_eq!(role(control::DOCUMENT), "document");
        assert_eq!(role(control::EDIT), "field");
    }

    #[test]
    fn maps_controls_and_never_lists_password_fields_or_other_processes() {
        let me = TargetBinding {
            pid: 10,
            start_time: 99,
        };
        let el = |control_type, name: &str, pid, rect| UiaElement {
            control_type,
            name: name.into(),
            is_enabled: true,
            process_id: pid,
            rect,
            ..Default::default()
        };
        let mut pw = el(control::EDIT, "Password", 10, [0, 40, 100, 20]);
        pw.is_password = true;
        pw.value = Some("hunter2".into());
        let mut window = el(control::WINDOW, "Sign in", 10, [0, 0, 400, 300]);
        window.children = vec![
            el(control::EDIT, "User", 10, [0, 10, 100, 20]),
            pw,
            el(control::BUTTON, "OK", 10, [0, 80, 50, 20]),
            el(control::BUTTON, "Injected", 11, [0, 120, 50, 20]),
        ];
        let start = |pid: u32| Some(if pid == 10 { 99 } else { 1 });
        let node = to_ax(&window, &start);
        assert_eq!(node.children[1].value, None);
        let (table, _) = element_table(&[node], me, [400, 300]);
        let names: Vec<_> = table
            .iter()
            .map(|e| (e.role.as_str(), e.title.clone().unwrap()))
            .collect();
        assert_eq!(names, vec![("field", "User".to_string()), ("button", "OK".to_string())]);
        assert_eq!(role(control::SPLIT_BUTTON), "button");
        assert_eq!(role(12345), "group");
    }

    #[test]
    fn rects_map_into_the_frame() {
        // A 2560-wide region shown in a 1280-wide frame, offset by its origin.
        assert_eq!(
            frame_rect([300.0, 200.0, 100.0, 40.0], [100.0, 100.0, 2560.0, 1600.0], [1280, 800]),
            [100, 50, 50, 20]
        );
        assert_eq!(
            frame_rect([0.0, 0.0, 10.0, 10.0], [0.0, 0.0, 100.0, 100.0], [100, 100]),
            [0, 0, 10, 10]
        );
    }

    fn fixture() -> (UiaElement, TargetBinding) {
        let me = TargetBinding {
            pid: 10,
            start_time: 99,
        };
        let mut field = UiaElement {
            handle: 1,
            control_type: control::EDIT,
            name: "Name".into(),
            is_enabled: true,
            process_id: 10,
            rect: [10, 20, 200, 24],
            ..Default::default()
        };
        field.patterns.value = true;
        let mut button = UiaElement {
            handle: 2,
            control_type: control::BUTTON,
            name: "Press me".into(),
            is_enabled: true,
            process_id: 10,
            rect: [10, 100, 90, 30],
            ..Default::default()
        };
        button.patterns.invoke = true;
        let mut pw = UiaElement {
            handle: 3,
            control_type: control::EDIT,
            name: "Press me".into(),
            is_password: true,
            is_enabled: true,
            process_id: 10,
            rect: [10, 100, 90, 30],
            ..Default::default()
        };
        pw.patterns = Patterns {
            invoke: true,
            value: true,
            ..Default::default()
        };
        let window = UiaElement {
            handle: 0,
            control_type: control::WINDOW,
            name: "Fixture".into(),
            is_enabled: true,
            process_id: 10,
            rect: [0, 0, 400, 300],
            children: vec![pw, field, button],
            ..Default::default()
        };
        (window, me)
    }

    #[test]
    fn locate_finds_the_table_element_and_never_a_password_field() {
        let (window, me) = fixture();
        let start = |pid: u32| (pid == 10).then_some(99);
        let (table, _) = element_table(&[to_ax(&window, &start)], me, [400, 300]);
        let button = table.iter().find(|e| e.role == "button").unwrap();
        // The password field has the same name and rect; it is skipped, the button found.
        assert_eq!(
            locate(std::slice::from_ref(&window), button, &start, me)
                .unwrap()
                .handle,
            2
        );
        let mut moved = button.clone();
        moved.y += 5;
        assert!(locate(std::slice::from_ref(&window), &moved, &start, me).is_none());
        let reused = TargetBinding { pid: 10, start_time: 1 };
        assert!(
            locate(std::slice::from_ref(&window), button, &start, reused).is_none(),
            "pid reused"
        );
    }

    #[test]
    fn actions_pick_a_pattern_without_the_pointer() {
        let (window, _) = fixture();
        let [pw, field, button] = [&window.children[0], &window.children[1], &window.children[2]];
        assert_eq!(plan_act(button, &AxAction::Press, None, false).unwrap(), UiaAct::Invoke);
        assert_eq!(
            plan_act(button, &AxAction::Focus, None, false).unwrap().via(),
            "ax-focus"
        );
        assert!(plan_act(button, &AxAction::Insert("x".into()), None, false).is_err());
        assert_eq!(plan_act(field, &AxAction::Press, None, false).unwrap(), UiaAct::Focus);
        let insert = AxAction::Insert("lo".into());
        let set = plan_act(field, &insert, Some("hel"), false).unwrap();
        assert_eq!((set.via(), set), ("ax-value", UiaAct::SetValue("hello".into())));
        let empty = plan_act(field, &insert, Some(""), false).unwrap();
        assert_eq!(empty, UiaAct::SetValue("lo".into()));
        assert!(plan_act(field, &insert, None, false).is_err());
        assert!(plan_act(pw, &AxAction::Insert("secret".into()), None, false).is_err());
        assert!(plan_act(pw, &AxAction::Press, None, false).is_err());
        let mut check = UiaElement {
            control_type: control::CHECK_BOX,
            ..Default::default()
        };
        check.patterns.toggle = true;
        assert_eq!(plan_act(&check, &AxAction::Press, None, false).unwrap(), UiaAct::Toggle);
        let text = UiaElement {
            control_type: control::TEXT,
            ..Default::default()
        };
        assert!(plan_act(&text, &AxAction::Press, None, false).is_err());
    }

    #[test]
    fn default_action_is_the_last_press_fallback_and_never_for_passwords() {
        // A classic Win32 control with only LegacyIAccessible: pressable without the pointer.
        let mut legacy = UiaElement {
            control_type: control::BUTTON,
            ..Default::default()
        };
        legacy.patterns.default_action = true;
        let act = plan_act(&legacy, &AxAction::Press, None, false).unwrap();
        assert_eq!((act.via(), act), ("ax-press", UiaAct::DefaultAction));
        // A modern pattern always wins; a text field is still focused, not "pressed".
        legacy.patterns.invoke = true;
        assert_eq!(
            plan_act(&legacy, &AxAction::Press, None, false).unwrap(),
            UiaAct::Invoke
        );
        let mut field = UiaElement {
            control_type: control::EDIT,
            ..Default::default()
        };
        field.patterns.default_action = true;
        assert_eq!(plan_act(&field, &AxAction::Press, None, false).unwrap(), UiaAct::Focus);
        // Never on a password field, and never for typing.
        let mut pw = UiaElement {
            control_type: control::EDIT,
            is_password: true,
            ..Default::default()
        };
        pw.patterns.default_action = true;
        assert!(plan_act(&pw, &AxAction::Press, None, false).is_err());
        let mut other = UiaElement {
            control_type: control::BUTTON,
            ..Default::default()
        };
        other.patterns.default_action = true;
        assert!(plan_act(&other, &AxAction::Insert("x".into()), None, false).is_err());
    }

    #[test]
    fn values_are_read_for_plain_fields_only() {
        assert!(reads_value(control::EDIT, false, false));
        assert!(!reads_value(control::EDIT, true, false), "password field");
        assert!(!reads_value(control::EDIT, false, true), "under a password field");
        assert!(!reads_value(control::BUTTON, false, false));
        assert!(!reads_value(control::DOCUMENT, false, false), "documents can be huge");
        assert_eq!(clip_value(&"x".repeat(500)).len(), MAX_VALUE_CHARS);
        assert!(
            !property::CACHED.contains(&30045),
            "the value is never in the cache request"
        );
    }
    #[test]
    fn background_refuses_focus_stealing_actions() {
        // #747: in Background mode, Focus and Press-on-a-field (which plans
        // to Focus) would steal the foreground window. Refuse recoverably.
        let button = UiaElement {
            control_type: control::BUTTON,
            patterns: Patterns {
                invoke: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let field = UiaElement {
            control_type: control::EDIT,
            patterns: Patterns {
                value: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let err = plan_act(&button, &AxAction::Focus, None, true).unwrap_err();
        assert!(err.starts_with("background_focus"), "{err}");
        let err = plan_act(&field, &AxAction::Press, None, true).unwrap_err();
        assert!(err.starts_with("background_focus"), "{err}");
        // Invoke and SetValue still run in Background.
        assert_eq!(plan_act(&button, &AxAction::Press, None, true).unwrap(), UiaAct::Invoke);
        assert!(matches!(
            plan_act(&field, &AxAction::Insert("x".into()), Some(""), true).unwrap(),
            UiaAct::SetValue(_)
        ));
        // Drive mode (background=false) keeps Focus.
        assert_eq!(plan_act(&button, &AxAction::Focus, None, false).unwrap(), UiaAct::Focus);
    }
}
