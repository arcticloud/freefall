//! The pages' side of the WebView2 bridge, pure: the HTML each window loads
//! (one template, `style.css` and `app.js` inlined under a strict CSP with a
//! per-load nonce), the JSON the shell posts, and what the page posts back.
//!
//! Page to shell: a [`UiAction`] as JSON (`{"type":"ask","text":"..."}`), or
//! one of the shell's own `ui_*` messages ([`PageMsg`]). Shell to page:
//! `{"type":"view", ...AppView, "ui": {...}}`, `{"type":"ui_shown"}` when the
//! panel opens, `{"type":"ui_nav", ...}` to open a tab or step.

use crate::contracts::{AppView, UiAction};
use serde::Serialize;

const TEMPLATE: &str = include_str!("../../ui/index.html");
const CSS: &str = include_str!("../../ui/style.css");
const JS: &str = include_str!("../../ui/app.js");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageKind {
    Panel,
    Settings,
    History,
    Onboarding,
}

impl PageKind {
    pub const ALL: [PageKind; 4] = [PageKind::Panel, PageKind::Settings, PageKind::History, PageKind::Onboarding];

    pub fn name(self) -> &'static str {
        match self {
            PageKind::Panel => "panel",
            PageKind::Settings => "settings",
            PageKind::History => "history",
            PageKind::Onboarding => "onboarding",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            PageKind::Panel => "Heffy",
            PageKind::Settings => "Heffy Settings",
            PageKind::History => "Heffy History",
            PageKind::Onboarding => "Welcome to Heffy",
        }
    }
}

/// The page for `kind`. `nonce` goes into the CSP and on the inline style
/// and script; `backdrop` lets the window's Mica / acrylic show through.
pub fn html(kind: PageKind, nonce: &str, backdrop: bool) -> String {
    let csp = format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; img-src data:; \
         font-src 'none'; connect-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; \
         worker-src 'none'; manifest-src 'none'; base-uri 'none'; form-action 'none'"
    );
    TEMPLATE
        .replace("{{CSP}}", &csp)
        .replace("{{PAGE}}", kind.name())
        .replace("{{BACKDROP}}", if backdrop { "1" } else { "0" })
        .replace("{{TITLE}}", kind.title())
        .replace("{{NONCE}}", nonce)
        // The companions' drawings (Settings, onboarding) and the app mark,
        // as data the script reads; built in, `<` escaped.
        .replacen("{{DATA}}", &crate::companion::page_json(matches!(kind, PageKind::Settings | PageKind::Onboarding)), 1)
        // Last: the stylesheet and script are inserted whole, never scanned
        // for placeholders.
        .replacen("{{CSS}}", CSS, 1)
        .replacen("{{JS}}", JS, 1)
}

/// A fresh nonce: 128 random bits from the OS-seeded hasher keys, hex.
pub fn nonce() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for _ in 0..2 {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// What the shell knows that the view does not: the shortcuts as they are
/// registered, running apps for Private mode, installed voices, the
/// microphone privacy switch.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct UiExtras {
    pub talk: String,
    pub open: String,
    /// The talk or open shortcut could not be set as asked.
    pub shortcut_error: Option<String>,
    /// Why the talk default is not Ctrl+Space on this PC.
    pub talk_note: Option<String>,
    pub apps: Vec<String>,
    pub voices: Vec<String>,
    /// `allowed`, `denied` or `unknown` (Settings > Privacy > Microphone).
    pub mic_access: String,
    /// The talk-key hook is running.
    pub hook_ok: bool,
}

/// A developer switch from the environment (`FREEFALL_DEVTOOLS`,
/// `FREEFALL_UI_DEBUG`): it counts in a debug build only (S4i).
pub fn dev_value(value: Option<String>, debug: bool) -> Option<String> {
    value.filter(|_| debug)
}

/// [`dev_value`] of the variable `name` in this build.
pub fn dev_env(name: &str) -> Option<String> {
    dev_value(std::env::var(name).ok(), cfg!(debug_assertions))
}

pub fn view_message(view: &AppView, ui: &UiExtras) -> String {
    let mut v = serde_json::to_value(view).unwrap_or_else(|_| serde_json::json!({}));
    if let Some(o) = v.as_object_mut() {
        o.insert("type".into(), "view".into());
        // S15: never more than the app keeps, whatever the view holds.
        if let Some(a) = view.answer.as_deref().filter(|a| a.len() > crate::contracts::MAX_ANSWER_CHARS) {
            o.insert("answer".into(), crate::contracts::clamp_answer(a).into());
        }
        o.insert("ui".into(), serde_json::to_value(ui).unwrap_or_default());
    }
    v.to_string()
}

/// What a page posted.
#[derive(Clone, Debug, PartialEq)]
pub enum PageMsg {
    Action(UiAction),
    /// The page's script is running; send it the view.
    Ready,
    /// The page has drawn its first view: the window may show.
    Painted,
    /// The panel's natural height in CSS pixels.
    Size(f64),
    /// A shortcut recorder is listening (every key must reach the page).
    Record(bool),
    Copy(String),
    OpenUrl(String),
    /// Open the licences of Heffy and what it includes ([`licences_file`]).
    OpenLicences,
    /// Close this window (onboarding finished, a Done button).
    Close,
    /// Refresh the running apps for the Private mode picker.
    RefreshApps,
    /// A script error in the page, for the log.
    Error(String),
    Unknown(String),
}

pub fn parse_message(json: &str) -> PageMsg {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return PageMsg::Unknown(json.chars().take(200).collect());
    };
    let t = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    match t {
        "ui_ready" => PageMsg::Ready,
        "ui_painted" => PageMsg::Painted,
        "ui_size" => PageMsg::Size(v.get("height").and_then(|h| h.as_f64()).unwrap_or(0.0)),
        "ui_record" => PageMsg::Record(v.get("on").and_then(|b| b.as_bool()).unwrap_or(false)),
        "ui_copy" => PageMsg::Copy(s("text")),
        "ui_open_url" => PageMsg::OpenUrl(s("url")),
        "ui_open_licences" => PageMsg::OpenLicences,
        "ui_close" => PageMsg::Close,
        "ui_apps" => PageMsg::RefreshApps,
        "ui_error" => PageMsg::Error(s("message")),
        _ => match serde_json::from_value::<UiAction>(v) {
            Ok(a) => PageMsg::Action(a),
            Err(_) => PageMsg::Unknown(json.chars().take(200).collect()),
        },
    }
}

/// The WebView2 navigation filter. The first navigation is the page the
/// shell loads (`NavigateToString`, an `about:blank` or `data:text/html`
/// document): it is allowed and its URI kept in `ours`. Every later one is
/// refused: a link, a form, a reload, a dropped link, a `data:` URI a
/// script or the agent made.
pub fn first_navigation(ours: &mut Option<String>, uri: &str) -> bool {
    if ours.is_some() {
        return false;
    }
    if !(uri == "about:blank" || uri.starts_with("data:text/html")) {
        return false;
    }
    *ours = Some(uri.to_string());
    true
}

/// A message counts only from the document the shell loaded. WebView2
/// starts a `NavigateToString` page as a `data:text/html` navigation and
/// then reports its source as `about:blank`; no other navigation is ever
/// allowed after it ([`first_navigation`]), so that is still ours.
pub fn same_source(ours: &str, source: &str) -> bool {
    !source.is_empty() && (source == ours || ours.starts_with("data:text/html") && source == "about:blank")
}

/// Links a page may open in the browser: where to get each provider's key,
/// the project, local model servers, and the microphone privacy page.
pub fn allowed_url(url: &str) -> bool {
    const EXACT: &[&str] = &["ms-settings:privacy-microphone", "ms-settings:sound", "ms-settings:startupapps"];
    if EXACT.contains(&url) {
        return true;
    }
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.contains('@') || host.contains(':') {
        return false;
    }
    const HOSTS: &[&str] = &[
        "openrouter.ai",
        "platform.openai.com",
        "console.anthropic.com",
        "aistudio.google.com",
        "platform.deepseek.com",
        "console.groq.com",
        // The model step: how to install Codex (the ChatGPT plan), and
        // Anthropic's page on the API credits of Claude plans.
        "learn.chatgpt.com",
        "support.claude.com",
        "ollama.com",
        "lmstudio.ai",
        "github.com",
        // Speech to text: each service's own prices page and key page.
        "groq.com",
        "console.groq.com",
        "www.assemblyai.com",
        "deepgram.com",
        "console.deepgram.com",
        "ai.google.dev",
        "developers.openai.com",
    ];
    // S4d: on GitHub only the owner's repository (releases, source,
    // licences), never another repository's release page.
    let path = &rest[host.len()..];
    // U3-9 (N6): no dot segments, escapes or backslashes, which a browser
    // folds into another path (`/arcticloud/heffy/../../x/y`).
    let lower = path.to_ascii_lowercase();
    if path.contains('\\') || lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") {
        return false;
    }
    if path.split(['/', '?', '#']).any(|seg| seg == "." || seg == "..") {
        return false;
    }
    let github_ok = host != "github.com" || path == "/arcticloud/heffy" || path.starts_with("/arcticloud/heffy/");
    HOSTS.contains(&host) && github_ok && url.chars().all(|c| !c.is_control() && c != ' ')
}

/// The licences of Heffy's parts that come from others (the project it
/// started from, Python, the brain's packages), next to Heffy's own
/// LICENSE.txt in the install folder. build-msi.ps1 stages it from
/// `clients/windows/packaging/THIRD-PARTY-NOTICES.txt`.
pub const LICENCES_NAME: &str = "THIRD-PARTY-NOTICES.txt";
/// The same file in the repository, for a build that is not installed.
pub const LICENCES_URL: &str = "https://github.com/arcticloud/heffy/blob/main/clients/windows/packaging/THIRD-PARTY-NOTICES.txt";

/// `<install>\THIRD-PARTY-NOTICES.txt` for the app at
/// `<install>\bin\heffy.exe`, when it is there as a file. The page only asks
/// for "the licences"; it never names a path.
pub fn licences_file(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let file = exe.parent()?.parent()?.join(LICENCES_NAME);
    std::fs::metadata(&file).ok().filter(|m| m.is_file()).map(|_| file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{Settings, Shortcut};

    #[test]
    fn every_page_is_self_contained_under_a_strict_csp() {
        for k in PageKind::ALL {
            let h = html(k, "abc123", true);
            assert!(h.contains("script-src 'nonce-abc123'"));
            assert!(h.contains("default-src 'none'"));
            assert!(!h.contains("unsafe-inline") && !h.contains("unsafe-eval"));
            assert!(h.contains(&format!("data-page=\"{}\"", k.name())));
            assert!(!h.contains("{{"), "no placeholder left in {k:?}");
            assert!(!h.contains("src=\"http") && !h.contains("url(http") && !h.contains("url(\"http"), "nothing loads from the network");
            assert!(h.contains("<script nonce=\"abc123\">") && h.contains("<style nonce=\"abc123\">"));
        }
        assert_ne!(nonce(), nonce());
        // The companion data is JSON that cannot end its script element.
        for k in PageKind::ALL {
            let h = html(k, "n", false);
            let open = "<script type=\"application/json\" id=\"companion-data\">";
            let start = h.find(open).expect("the data element") + open.len();
            let end = start + h[start..].find("</script>").unwrap();
            let v: serde_json::Value = serde_json::from_str(&h[start..end]).expect("valid JSON");
            assert!(v["mark"]["small"].is_array(), "the mark on {k:?}");
            let n = v["companions"].as_array().unwrap().len();
            if matches!(k, PageKind::Settings | PageKind::Onboarding) {
                assert_eq!(n, crate::companion::all().len());
                assert_eq!(v["companions"][0]["id"], crate::companion::DEFAULT_ID);
            } else {
                assert_eq!(n, 0, "{k:?} needs only the mark");
            }
        }
        assert_eq!(nonce().len(), 32);
    }

    /// The accent is cobalt #3D5BFF, not the orange of the app Heffy was
    /// forked from, and the owner said no to violet. No colour in the pages
    /// may be orange or violet (the yellow "waiting", the red error and
    /// listening dot, the green done are other hues and stay), white text
    /// on the primary button reads at 4.5:1, accent text on the window at
    /// 4.5:1, and the accent itself at 3:1 as a control colour.
    #[test]
    fn the_accent_is_cobalt_and_no_page_colour_is_orange_or_violet() {
        fn rgb(h: &str) -> [f64; 3] {
            let v = u32::from_str_radix(h, 16).unwrap();
            [((v >> 16) & 255) as f64, ((v >> 8) & 255) as f64, (v & 255) as f64]
        }
        fn hue_sat(c: [f64; 3]) -> (f64, f64) {
            let [r, g, b] = c.map(|x| x / 255.0);
            let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
            let d = mx - mn;
            if d < 1e-9 {
                return (0.0, 0.0);
            }
            let l = (mx + mn) / 2.0;
            let sat = d / (1.0 - (2.0 * l - 1.0).abs());
            let h = if mx == r { ((g - b) / d).rem_euclid(6.0) } else if mx == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
            (h * 60.0, sat)
        }
        fn lum(c: [f64; 3]) -> f64 {
            let f = |x: f64| {
                let x = x / 255.0;
                if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
        }
        let ratio = |a: [f64; 3], b: [f64; 3]| {
            let (x, y) = (lum(a), lum(b));
            (x.max(y) + 0.05) / (x.min(y) + 0.05)
        };
        let mut colours = Vec::new();
        for src in [CSS, JS] {
            for (i, _) in src.match_indices('#') {
                let hex: String = src[i + 1..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
                if hex.len() == 6 {
                    colours.push((format!("#{hex}"), rgb(&hex)));
                }
            }
            for (i, _) in src.match_indices("rgba(") {
                let body = &src[i + 5..i + src[i..].find(')').unwrap()];
                // A colour built in code ('rgba(' + r + ...) is not a literal.
                let Ok(n) = body.split(',').map(|t| t.trim().parse::<f64>()).collect::<Result<Vec<_>, _>>() else { continue };
                colours.push((format!("rgba({body})"), [n[0], n[1], n[2]]));
            }
        }
        assert!(colours.len() > 100, "{}", colours.len());
        for (name, c) in &colours {
            let (h, sat) = hue_sat(*c);
            assert!(!(sat > 0.45 && (8.0..36.0).contains(&h)), "orange colour {name} (hue {h:.0})");
            assert!(!(sat > 0.35 && (245.0..300.0).contains(&h)), "violet colour {name} (hue {h:.0})");
        }
        let var = |name: &str| {
            let at = CSS.find(&format!("  --{name}: #")).unwrap_or_else(|| panic!("--{name}"));
            let hex = &CSS[at + name.len() + 7..at + name.len() + 13];
            (hex.to_ascii_lowercase(), rgb(hex))
        };
        assert_eq!(var("canopy").0, "3d5bff");
        assert_eq!(var("action").0, "3d5bff");
        let white = [255.0; 3];
        for v in ["action", "action-hi"] {
            assert!(ratio(white, var(v).1) >= 4.5, "white on --{v}");
        }
        for v in ["surface", "raised"] {
            assert!(ratio(var("canopy-text").1, var(v).1) >= 4.5, "--canopy-text on --{v}");
            assert!(ratio(var("canopy-hi").1, var(v).1) >= 3.0, "--canopy-hi on --{v}");
        }
        // Cobalt itself is a fill and a mark on the window; on a raised
        // surface it is darker than 3:1, so the focus ring uses --canopy-hi.
        assert!(ratio(var("canopy").1, var("surface").1) >= 3.0);
        assert!(CSS.contains(":focus-visible { outline: 2px solid var(--canopy-hi);"));
        // The overlay (pill, drawings, confirmation) uses the same cobalt.
        let light = crate::overlay::theme::Palette::new(false);
        assert_eq!([light.canopy.r, light.canopy.g, light.canopy.b].map(|x| (x * 255.0).round() as u8), [0x3D, 0x5B, 0xFF]);
        for dark in [false, true] {
            let p = crate::overlay::theme::Palette::new(dark);
            for c in [p.canopy, p.canopy_hi, p.canopy_deep] {
                let (h, _) = hue_sat([c.r as f64 * 255.0, c.g as f64 * 255.0, c.b as f64 * 255.0]);
                assert!((215.0..245.0).contains(&h), "overlay accent hue {h:.0}");
            }
        }
    }

    /// Two branches each added a helper called `checkLine`; in one script the
    /// later declaration silently replaces the earlier one, the onboarding
    /// threw on its first view and drew nothing. No two functions at the top
    /// of app.js may share a name.
    #[test]
    fn no_two_functions_in_the_page_script_share_a_name() {
        let mut seen = std::collections::HashMap::new();
        for (n, line) in JS.lines().enumerate() {
            let rest = line.strip_prefix("  function ").or_else(|| line.strip_prefix("  async function "));
            let Some(rest) = rest else { continue };
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$').collect();
            if let Some(first) = seen.insert(name.clone(), n + 1) {
                panic!("app.js declares {name} twice, on lines {first} and {}", n + 1);
            }
        }
        assert!(seen.contains_key("checkLine") && seen.contains_key("sttCheckLine"), "{:?}", seen.len());
    }

    /// Merge 3: voice added three keys to the controller's list, and the API
    /// keys tab showed them by their variable names with no place to get one.
    /// Every key the app can store has a plain name there, and the note no
    /// longer says only the OpenAI key goes along for voice.
    #[test]
    fn every_stored_key_has_a_name_in_the_api_keys_tab() {
        let at = JS.find("const KEY_NAMES = {").expect("KEY_NAMES");
        let names = &JS[at..at + JS[at..].find("};").unwrap()];
        for env in crate::contracts::KEY_ENVS {
            assert!(names.contains(&format!("{env}: '")), "{env} has no name in the API keys tab");
        }
        assert!(!JS.contains("(and the OpenAI key, for voice)"));
        assert!(JS.contains("STT_SERVICES.find((x) => x.key === env)"), "speech keys link to where to get one");
    }

    /// Merge 3, the onboarding of four branches: Connect a brain first
    /// (connect), then the disclosure, permissions, voice with the wake word
    /// box (voice), Choose your companion (companion) and practice. Every
    /// step has its title, body and hero, the pills count the tabs the steps
    /// name, and the step line says "of" that count, not a fixed three.
    #[test]
    fn the_onboarding_has_every_branchs_step_in_order_and_pills_for_each() {
        let ob = &JS[JS.find("function OnboardingPage()").unwrap()..];
        let ob = &ob[..ob.find("\n  }\n").or_else(|| ob.find("\n  }\r\n")).unwrap()];
        let list = |name: &str| -> Vec<String> {
            let at = ob.find(&format!("const {name} = ")).unwrap_or_else(|| panic!("{name}"));
            let line = &ob[at..at + ob[at..].find(';').unwrap()];
            line.split(['[', '{']).nth(1).unwrap().split([',', ']', '}']).map(|t| t.trim().trim_matches('\'').to_string()).filter(|t| !t.is_empty()).collect()
        };
        let steps = list("STEPS");
        assert_eq!(steps, ["agent", "share", "permissions", "voice", "companion", "practice"]);
        let tabs = list("TABS");
        assert_eq!(tabs, ["Brain", "Permissions", "Voice", "Companion"]);
        let tab_of = list("TAB_OF");
        let mut indices: Vec<i32> = tab_of.iter().map(|kv| kv.split(':').nth(1).unwrap().trim().parse().unwrap()).collect();
        assert_eq!(tab_of.len(), steps.len(), "every step has a pill: {tab_of:?}");
        indices.retain(|i| *i >= 0);
        indices.dedup();
        assert_eq!(indices, (0..tabs.len() as i32).collect::<Vec<_>>(), "each pill is one step's or more, in order");
        for key in ["COPY", "bodies", "heroes"] {
            let at = ob.find(&format!("const {key} = ")).unwrap();
            let block = &ob[at..at + ob[at..].find("};").unwrap()];
            for s in &steps {
                assert!(block.contains(&format!("{s}:")), "{key} has no {s}");
            }
        }
        assert!(ob.contains("' of ' + TABS.length"), "the step line counts the pills");
        assert!(!ob.contains("of 3"), "no fixed count of three");
        // The wake word is on for a new install, so the permission step's
        // microphone line says it also listens for the name.
        assert!(JS.contains("'Hears you while you hold the talk keys, and listens on this PC for its name while the wake word is on.'"));
    }

    /// A page goes to WebView2 through `NavigateToString`, which refuses more
    /// than 2 MB, and the page becomes a base64 `data:` URL (4/3 the size).
    /// The companions ride inline in Settings and the onboarding, so a heavy
    /// art set must fail here and not as a blank Settings window.
    #[test]
    fn every_page_fits_what_webview2_can_load() {
        const BUDGET: usize = 1_400_000;
        for k in PageKind::ALL {
            let n = html(k, "n", false).len();
            assert!(n < BUDGET, "{k:?} is {n} bytes; WebView2 loads at most about {BUDGET} (the companion assets are too heavy)");
        }
    }

    #[test]
    fn the_licences_are_the_installed_file_next_to_bin() {
        let root = std::env::temp_dir().join(format!("heffy-licences-{}", std::process::id()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("heffy.exe");
        assert_eq!(licences_file(&exe), None, "a build that is not installed has no file");
        std::fs::create_dir_all(root.join(LICENCES_NAME)).unwrap();
        assert_eq!(licences_file(&exe), None, "a folder of that name is not the file");
        std::fs::remove_dir(root.join(LICENCES_NAME)).unwrap();
        std::fs::write(root.join(LICENCES_NAME), "notices").unwrap();
        assert_eq!(licences_file(&exe), Some(root.join(LICENCES_NAME)));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(allowed_url(LICENCES_URL));
        assert_eq!(parse_message(r#"{"type":"ui_open_licences"}"#), PageMsg::OpenLicences);
        assert_eq!(parse_message(r#"{"type":"ui_open_licences","path":"C:\\Windows\\x.exe"}"#), PageMsg::OpenLicences);
    }

    #[test]
    fn page_messages_are_actions_or_shell_requests() {
        assert_eq!(parse_message(r#"{"type":"ask","text":"hi"}"#), PageMsg::Action(UiAction::Ask { text: "hi".into() }));
        assert_eq!(parse_message(r#"{"type":"stop"}"#), PageMsg::Action(UiAction::Stop));
        assert_eq!(parse_message(r#"{"type":"set_mode","mode":"drive"}"#), PageMsg::Action(UiAction::SetMode { mode: "drive".into() }));
        assert_eq!(parse_message(r#"{"type":"ui_size","height":512.5}"#), PageMsg::Size(512.5));
        assert_eq!(parse_message(r#"{"type":"ui_record","on":true}"#), PageMsg::Record(true));
        assert_eq!(parse_message(r#"{"type":"ui_ready"}"#), PageMsg::Ready);
        assert!(matches!(parse_message("not json"), PageMsg::Unknown(_)));
        assert!(matches!(parse_message(r#"{"type":"format_disk"}"#), PageMsg::Unknown(_)));
        // A whole settings object round-trips (the Settings page posts it).
        let mut s = Settings::default();
        s.talk_shortcut = Shortcut::CTRL_SHIFT_SPACE;
        let json = serde_json::to_string(&UiAction::SaveSettings { settings: s.clone() }).unwrap();
        assert_eq!(parse_message(&json), PageMsg::Action(UiAction::SaveSettings { settings: s }));
    }

    #[test]
    fn the_view_message_carries_type_and_extras() {
        let mut view = AppView::default();
        view.answer = Some("42".into());
        let ui = UiExtras { talk: "Ctrl+Space".into(), ..Default::default() };
        let v: serde_json::Value = serde_json::from_str(&view_message(&view, &ui)).unwrap();
        assert_eq!(v["type"], "view");
        assert_eq!(v["answer"], "42");
        assert_eq!(v["ui"]["talk"], "Ctrl+Space");
        assert_eq!(v["settings"]["talk_shortcut"]["vk"], 32);
    }

    /// S4i: DevTools and the page trace are for debug builds only.
    #[test]
    fn developer_switches_count_in_debug_builds_only() {
        assert_eq!(dev_value(Some("1".into()), true).as_deref(), Some("1"));
        assert_eq!(dev_value(Some("1".into()), false), None);
        assert_eq!(dev_value(None, true), None);
    }

    /// S15: megabytes of model text never reach the page.
    #[test]
    fn the_view_message_clamps_the_answer() {
        let mut view = AppView::default();
        view.answer = Some("x".repeat(1_000_000));
        let v: serde_json::Value = serde_json::from_str(&view_message(&view, &UiExtras::default())).unwrap();
        let a = v["answer"].as_str().unwrap();
        assert!(a.chars().count() <= crate::contracts::MAX_ANSWER_CHARS, "{}", a.len());
        assert!(a.ends_with("characters not shown]"), "{}", &a[a.len() - 40..]);
    }

    /// N4: the card's whole text reaches the page, and the page writes it
    /// as text into a box that scrolls and keeps its lines.
    #[test]
    fn the_confirm_card_shows_the_whole_text_as_text() {
        let mut view = AppView::default();
        view.confirm = Some(crate::contracts::ConfirmView {
            id: "d1".into(),
            summary: "type: 851 characters".into(),
            seconds_left: 8.0,
            detail: Some("<b>line one</b>\nline two".into()),
        });
        let v: serde_json::Value = serde_json::from_str(&view_message(&view, &UiExtras::default())).unwrap();
        assert_eq!(v["confirm"]["detail"], "<b>line one</b>\nline two");
        view.confirm.as_mut().unwrap().detail = None;
        let v: serde_json::Value = serde_json::from_str(&view_message(&view, &UiExtras::default())).unwrap();
        assert!(v["confirm"].get("detail").is_none());
        assert!(JS.contains("setText(cDetail, c.detail"), "the detail is set as text, never as markup");
        assert!(!JS.contains("cDetail.innerHTML"));
        let css = include_str!("../../ui/style.css");
        let rule = css.split(".p-confirm .c-detail").nth(1).expect("a style for the box").split('}').next().unwrap();
        for want in ["overflow-y: auto", "white-space: pre-wrap", "max-height"] {
            assert!(rule.contains(want), "{want} in {rule}");
        }
    }

    /// M2: a link dropped on the window or a `data:` page a script opens
    /// never loads, and its messages never count.
    #[test]
    fn only_the_first_page_loads_and_talks() {
        let mut ours = None;
        assert!(!first_navigation(&mut ours, "https://evil.example/"), "not even first");
        assert!(first_navigation(&mut ours, "data:text/html;charset=utf-8;base64,PCFk"));
        for later in ["data:text/html,<script>chrome.webview.postMessage(1)</script>", "about:blank", "https://openrouter.ai/", "file:///C:/x.html"] {
            assert!(!first_navigation(&mut ours, later), "{later}");
        }
        let ours = ours.unwrap();
        assert!(same_source(&ours, "about:blank"));
        assert!(same_source(&ours, &ours));
        assert!(!same_source(&ours, ""));
        assert!(!same_source(&ours, "data:text/html,evil"));
        assert!(!same_source(&ours, "https://evil.example/"));
        let mut blank = None;
        assert!(first_navigation(&mut blank, "about:blank"));
        assert!(!same_source(blank.as_deref().unwrap(), "data:text/html,x"));
    }

    #[test]
    fn only_known_links_open() {
        assert!(allowed_url("https://openrouter.ai/keys"));
        assert!(allowed_url("https://platform.openai.com/api-keys"));
        assert!(allowed_url("ms-settings:privacy-microphone"));
        assert!(allowed_url("https://console.groq.com/keys"));
        assert!(allowed_url("https://learn.chatgpt.com/docs/codex/cli"));
        assert!(!allowed_url("https://chatgpt.com/codex/install.ps1"), "the page links to the guide, never to a script");
        assert!(!allowed_url("http://openrouter.ai/keys"));
        assert!(!allowed_url("https://openrouter.ai.evil.com/"));
        assert!(!allowed_url("https://user@openrouter.ai/"));
        assert!(!allowed_url("https://openrouter.ai:444/"));
        assert!(!allowed_url("file:///C:/Windows/System32/calc.exe"));
        assert!(!allowed_url("ms-settings:"));
        assert!(!allowed_url("https://github.com/a b"));
        // S4d: GitHub links go to the owner's repository, never to someone
        // else's releases, and never to the repository's name before the
        // rename or to upstream's.
        assert!(allowed_url("https://github.com/arcticloud/heffy/releases"));
        assert!(allowed_url("https://github.com/arcticloud/heffy"));
        assert!(allowed_url(LICENCES_URL));
        assert!(!allowed_url("https://github.com/arcticloud/freefall"));
        assert!(!allowed_url("https://github.com/arcticloud/freefall/releases"));
        assert!(!allowed_url("https://github.com/walidboulanouar/freefall"));
        assert!(!allowed_url("https://github.com/walidboulanouar/freefall/releases"));
        assert!(!allowed_url("https://github.com/evil/heffy-installer/releases"));
        assert!(!allowed_url("https://github.com/arcticloud/heffy-evil"));
        assert!(!allowed_url("https://github.com/"));
        for url in [
            "https://github.com/arcticloud/heffy/../../anyone/repo/releases",
            "https://github.com/arcticloud/heffy/./../x",
            "https://github.com/arcticloud/heffy/%2e%2e/%2E%2E/x/releases",
            "https://github.com/arcticloud/heffy/..%2fx",
            "https://github.com/arcticloud/heffy/\\..\\x",
            "https://freefall.ai/download",
        ] {
            assert!(!allowed_url(url), "{url}");
        }
        // Speech-to-text services: their prices and key pages only.
        assert!(allowed_url("https://www.assemblyai.com/pricing"));
        assert!(allowed_url("https://console.groq.com/keys"));
        assert!(!allowed_url("https://groq.com.evil.net/pricing"));
        assert!(!allowed_url("https://assemblyai.com.evil.net/"));
        // The pages link only where this list lets them.
        let js = include_str!("../../ui/app.js");
        for url in js.split('\'').filter(|s| s.starts_with("https://")) {
            assert!(allowed_url(url), "{url}");
        }
        assert!(!js.contains("Check for updates once a day"), "no promise of an update check that does not exist");
    }
}
