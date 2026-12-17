//! `heffy --companion-sheet DIR`: draws every built-in companion in every
//! state through the overlay's own Direct2D path into PNG files, with no
//! window. Used to look at the art at 1x, 2x and 4x on light and dark
//! backgrounds (and at the app mark's sizes) before it ships.
//!
//! `heffy --companion-sheet DIR FILE.json ...` draws the given asset files
//! instead (a companion made by `svg2companion.py`, or a mark): a new art set
//! is looked at through the app's own renderer before it replaces anything.

use super::anim::{Rect, Vec2};
use super::model::Model;
use super::render::{Gfx, Mat, build_scene, mat_mul, scale, translate};
use super::theme::{Palette, Rgba};
use crate::companion::{self, Companion};
use crate::contracts::{BuddyState, OverlayCmd};
use std::path::{Path, PathBuf};

/// Light and dark desktop colours behind the tiles.
const BACKS: [(&str, Rgba); 2] = [
    ("light", Rgba { r: 0.965, g: 0.961, b: 0.949, a: 1.0 }),
    ("dark", Rgba { r: 0.106, g: 0.110, b: 0.149, a: 1.0 }),
];
const SCALES: [f64; 3] = [1.0, 2.0, 4.0];
/// Moments of each state drawn into the motion strips, seconds.
const AGES: [f64; 8] = [0.0, 0.15, 0.3, 0.5, 0.8, 1.2, 1.7, 2.4];

/// The companions and the mark the sheet draws: the built-in ones, or the
/// asset files named after DIR.
fn sources(files: &[String]) -> Result<(Vec<&'static Companion>, &'static str), String> {
    if files.is_empty() {
        return Ok((companion::all().iter().collect(), companion::MARK));
    }
    let mut list = Vec::new();
    let mut mark = companion::MARK;
    for f in files {
        let json: &'static str = Box::leak(std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?.into_boxed_str());
        let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("{f}: {e}"))?;
        if v.get("states").is_some() {
            list.push(&*Box::leak(Box::new(Companion::parse(json).map_err(|e| format!("{f}: {e}"))?)));
        } else if v.get("large").is_some() {
            mark = json;
        } else {
            return Err(format!("{f}: neither a companion nor a mark"));
        }
    }
    Ok((list, mark))
}

pub fn run(args: &[String]) -> Result<(), String> {
    let dir = PathBuf::from(args.first().ok_or("usage: heffy --companion-sheet DIR [ASSET.json ...]")?);
    let (list, mark) = sources(&args[1..])?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut g = Gfx::new().map_err(|e| e.to_string())?;
    let mut keys: Vec<&str> = companion::STATES.to_vec();
    keys.insert(1, companion::IDLE_WAKE);
    let mut index = String::new();
    for &c in &list {
        for key in &keys {
            for s in SCALES {
                for (bg, back) in BACKS {
                    // A still frame a little into the state (props have popped).
                    let name = format!("{}_{}_{}x_{}.png", c.id, key, s as u32, bg);
                    tile(&mut g, c, key, 1.0, 0.0, s, back, &dir.join(&name))?;
                    index.push_str(&format!("still {} {} {} {} {}\n", c.id, key, s as u32, bg, name));
                }
            }
            // Motion strip at 2x on both backgrounds, plus a 1x strip with a
            // loud and a quiet microphone for listening.
            for (bg, back) in BACKS {
                for (i, age) in AGES.iter().enumerate() {
                    let mic = if i % 2 == 0 { 0.8 } else { 0.1 };
                    let name = format!("{}_{}_t{}_{}.png", c.id, key, i, bg);
                    tile(&mut g, c, key, *age, mic, 2.0, back, &dir.join(&name))?;
                    index.push_str(&format!("motion {} {} {} {} {} {}\n", c.id, key, i, age, bg, name));
                }
            }
            // The full (picker) drawing at 96 px tall.
            for (bg, back) in BACKS {
                let name = format!("{}_{}_picker_{}.png", c.id, key, bg);
                picker(&mut g, c, key, back, bg == "dark", &dir.join(&name))?;
                index.push_str(&format!("picker {} {} {} {}\n", c.id, key, bg, name));
            }
        }
    }
    for size in [16u32, 20, 24, 32, 40, 48, 64, 128, 256] {
        for (kind, px) in [("mark", companion::mark_bgra_of(mark, size)), ("listening", companion::mark_bgra_listening_of(mark, size))] {
            let name = format!("mark_{kind}_{size}.png");
            write_png(&dir.join(&name), size, size, &px, true)?;
            index.push_str(&format!("mark {kind} {size} {name}\n"));
        }
    }
    for &c in &list {
        for (bg, back) in BACKS {
            for s in [1.0, 2.0] {
                for (name, _) in SCENES {
                    let file = format!("scene_{}_{}_{}x_{}.png", c.id, name, s as u32, bg);
                    scene(&mut g, c, name, s, bg == "dark", back, &dir.join(&file))?;
                    index.push_str(&format!("scene {} {} {} {} {}\n", c.id, name, s as u32, bg, file));
                }
            }
        }
    }
    std::fs::write(dir.join("index.txt"), index).map_err(|e| e.to_string())?;
    println!("wrote {}", dir.display());
    Ok(())
}

/// One overlay-size tile: the cursor-size or full drawing exactly as the
/// overlay places it at `s` px per pt, hotspot near the top-left, keyline on.
#[allow(clippy::too_many_arguments)]
fn tile(g: &mut Gfx, c: &'static Companion, key: &str, age: f64, mic: f64, s: f64, back: Rgba, out: &Path) -> Result<(), String> {
    let k = c.pt_per_unit();
    // The margin grows with the scale like the offset below, so a figure
    // that fills its box is not cut at 4x.
    let (w, h) = ((c.box_size.0 * k * s * 1.15 + 8.0 * s).ceil() as u32, (c.box_size.1 * k * s * 1.2 + 8.0 * s).ceil() as u32);
    let place: Mat = mat_mul(
        mat_mul(translate(-c.hotspot.0, -c.hotspot.1), scale(k * s)),
        translate(c.hotspot.0 * k * s + 6.0 * s, c.hotspot.1 * k * s + 10.0 * s),
    );
    let px = g.offscreen(w, h, back, |g| g.figure(c, key, age, mic, s, place, true)).map_err(|e| e.to_string())?;
    write_png(out, w, h, &px, false)
}

/// The full drawing fitted 96 px tall, as the picker shows it.
fn picker(g: &mut Gfx, c: &'static Companion, key: &str, back: Rgba, dark: bool, out: &Path) -> Result<(), String> {
    let (bx, by, bw, bh) = {
        let b = c.art(key).bounds(false);
        (b.0, b.1, b.2 - b.0, b.3 - b.1)
    };
    let (w, h) = (160u32, 112u32);
    let fit = (96.0 / bh).min(148.0 / bw);
    let place: Mat = mat_mul(
        mat_mul(translate(-bx, -by), scale(fit)),
        translate((w as f64 - bw * fit) / 2.0, (h as f64 - bh * fit) / 2.0),
    );
    // The picker never draws the cursor-size art: pretend it is big.
    let px = g.offscreen(w, h, back, |g| g.figure(c, key, 1.0, 0.4, 100.0, place, dark)).map_err(|e| e.to_string())?;
    write_png(out, w, h, &px, false)
}

/// Whole overlay frames, drawn by the overlay's own model and scene code:
/// (name, what happens before the frame is taken).
const SCENES: [(&str, &str); 6] = [
    ("flight", "flies to a point while working: lean, trail, label"),
    ("listening", "listening to a loud voice"),
    ("thinking", "thinking, with its label"),
    ("say", "says something in a bubble"),
    ("confirm", "asks before a risky step: the pill"),
    ("done", "has landed after the task"),
];

/// One overlay frame for `name` on a 460 x 260 pt piece of desktop at `s`
/// px per pt.
#[allow(clippy::too_many_arguments)]
fn scene(g: &mut Gfx, c: &'static Companion, name: &str, s: f64, dark: bool, back: Rgba, out: &Path) -> Result<(), String> {
    let (w, h) = ((460.0 * s) as u32, (260.0 * s) as u32);
    let mon = Rect::new(0.0, 0.0, w as f64, h as f64);
    let mut m = Model::new();
    let ptr = Vec2::new(90.0 * s, 170.0 * s);
    let mut now = 100.0;
    let run = |m: &mut Model, cmd: Option<OverlayCmd>, secs: f64, now: &mut f64| {
        if let Some(cmd) = cmd {
            m.apply(cmd, *now, ptr, s);
        }
        let end = *now + secs;
        while *now < end {
            *now += 1.0 / 60.0;
            m.advance(ptr, s, *now);
        }
    };
    // Set directly: an asset file from the command line is not built in.
    m.companion = c;
    run(&mut m, Some(OverlayCmd::Show { visible: true }), 0.5, &mut now);
    let state = |st: BuddyState, t: Option<&str>| Some(OverlayCmd::State { state: st, text: t.map(str::to_string) });
    match name {
        "flight" => {
            run(&mut m, state(BuddyState::Working, Some("Clicking Search")), 0.2, &mut now);
            run(&mut m, Some(OverlayCmd::Point { x: 380.0 * s, y: 70.0 * s }), 0.32, &mut now);
        }
        "listening" => {
            run(&mut m, state(BuddyState::Listening, None), 0.3, &mut now);
            run(&mut m, Some(OverlayCmd::MicLevel { level: 0.8 }), 0.6, &mut now);
        }
        "thinking" => run(&mut m, state(BuddyState::Thinking, None), 1.1, &mut now),
        "say" => {
            run(&mut m, state(BuddyState::Done, None), 1.0, &mut now);
            run(&mut m, Some(OverlayCmd::Say { text: "Jev Lindqvist works in Product Design, in Stockholm.".into() }), 1.3, &mut now);
        }
        "confirm" => {
            run(&mut m, Some(OverlayCmd::Point { x: 150.0 * s, y: 90.0 * s }), 1.2, &mut now);
            run(&mut m, Some(OverlayCmd::Confirm { id: "c1".into(), summary: "Press Send in Mail".into(), seconds: 8.0, more: false }), 0.6, &mut now);
        }
        _ => {
            run(&mut m, state(BuddyState::Working, None), 0.2, &mut now);
            run(&mut m, Some(OverlayCmd::Point { x: 200.0 * s, y: 110.0 * s }), 1.4, &mut now);
            run(&mut m, state(BuddyState::Done, None), 1.2, &mut now);
        }
    }
    let sc = build_scene(&m, &g.text, Palette::new(dark), vec![(mon, s)], ptr, None);
    let px = g.offscreen(w, h, back, |g| g.scene(&sc, mon)).map_err(|e| e.to_string())?;
    write_png(out, w, h, &px, false)
}

/// PNG with stored (uncompressed) deflate blocks: tiny and dependency-free.
/// `bgra` is straight (not premultiplied) BGRA.
pub fn write_png(path: &Path, w: u32, h: u32, bgra: &[u8], alpha: bool) -> Result<(), String> {
    let ch = if alpha { 4 } else { 3 };
    let mut raw = Vec::with_capacity((w as usize * ch + 1) * h as usize);
    for y in 0..h as usize {
        raw.push(0);
        for x in 0..w as usize {
            let i = (y * w as usize + x) * 4;
            raw.extend_from_slice(&[bgra[i + 2], bgra[i + 1], bgra[i]]);
            if alpha {
                raw.push(bgra[i + 3]);
            }
        }
    }
    let mut z = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, c) in chunks.iter().enumerate() {
        z.push(u8::from(i + 1 == chunks.len()));
        let n = c.len() as u16;
        z.extend_from_slice(&n.to_le_bytes());
        z.extend_from_slice(&(!n).to_le_bytes());
        z.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, if alpha { 6 } else { 2 }, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &z);
    chunk(&mut png, b"IEND", &[]);
    std::fs::write(path, png).map_err(|e| format!("{}: {e}", path.display()))
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let crc = crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(d: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in d {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}
