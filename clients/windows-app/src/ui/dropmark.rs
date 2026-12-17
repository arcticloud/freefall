// The Drop's pixels, pure Rust with no dependencies: included by icon.rs
// (the tray icon at run time) and by build.rs (the .ico in the exe and the
// installer), so both draw the same mark.

/// The drop outline in the 64-unit favicon space, flattened from
/// `M6 4 L44 15 C55 18 62 28 62 38 C62 52 51 62 38 62 C27 62 18 55 15 45 Z`.
fn outline() -> Vec<(f64, f64)> {
    let mut pts = vec![(6.0, 4.0), (44.0, 15.0)];
    let curves = [
        [(44.0, 15.0), (55.0, 18.0), (62.0, 28.0), (62.0, 38.0)],
        [(62.0, 38.0), (62.0, 52.0), (51.0, 62.0), (38.0, 62.0)],
        [(38.0, 62.0), (27.0, 62.0), (18.0, 55.0), (15.0, 45.0)],
    ];
    for c in curves {
        for i in 1..=24 {
            let t = i as f64 / 24.0;
            let u = 1.0 - t;
            let x = u * u * u * c[0].0 + 3.0 * u * u * t * c[1].0 + 3.0 * u * t * t * c[2].0 + t * t * t * c[3].0;
            let y = u * u * u * c[0].1 + 3.0 * u * u * t * c[1].1 + 3.0 * u * t * t * c[2].1 + t * t * t * c[3].1;
            pts.push((x, y));
        }
    }
    pts
}

fn inside(poly: &[(f64, f64)], x: f64, y: f64) -> bool {
    let mut c = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            c = !c;
        }
        j = i;
    }
    c
}

fn in_highlight(x: f64, y: f64) -> bool {
    // ellipse cx 33 cy 27 rx 9 ry 5.5 rotated -40 degrees
    let (s, c) = (40f64.to_radians().sin(), 40f64.to_radians().cos());
    let (dx, dy) = (x - 33.0, y - 27.0);
    let u = dx * c - dy * s;
    let v = dx * s + dy * c;
    (u / 9.0).powi(2) + (v / 5.5).powi(2) <= 1.0
}

fn gradient(t: f64) -> [f64; 3] {
    let stops = [
        (0.0, [0xff, 0x9a, 0x6a]),
        (0.55, [0xff, 0x6a, 0x35]),
        (1.0, [0xe8, 0x53, 0x2b]),
    ];
    let t = t.clamp(0.0, 1.0);
    for w in stops.windows(2) {
        let (a, ca) = w[0];
        let (b, cb) = w[1];
        if t <= b {
            let k = (t - a) / (b - a);
            return [0, 1, 2].map(|i| ca[i] as f64 + (cb[i] as f64 - ca[i] as f64) * k);
        }
    }
    [0xe8 as f64, 0x53 as f64, 0x2b as f64]
}

/// `size` x `size` pixels, top-down rows, BGRA with straight alpha (what a
/// 32-bit icon DIB wants). 8 x 8 samples per pixel.
pub fn drop_bgra(size: u32) -> Vec<u8> {
    let poly = outline();
    let n = 8;
    let scale = 64.0 / size as f64;
    let mut out = vec![0u8; (size * size * 4) as usize];
    for py in 0..size {
        for px in 0..size {
            let mut cover = 0.0;
            let mut rgb = [0.0f64; 3];
            for sy in 0..n {
                for sx in 0..n {
                    let x = (px as f64 + (sx as f64 + 0.5) / n as f64) * scale;
                    let y = (py as f64 + (sy as f64 + 0.5) / n as f64) * scale;
                    if inside(&poly, x, y) {
                        let mut c = gradient((x + y) / 128.0);
                        if in_highlight(x, y) {
                            c = c.map(|v| v + (255.0 - v) * 0.35);
                        }
                        cover += 1.0;
                        for i in 0..3 {
                            rgb[i] += c[i];
                        }
                    }
                }
            }
            if cover > 0.0 {
                let a = cover / (n * n) as f64;
                let o = ((py * size + px) * 4) as usize;
                out[o] = (rgb[2] / cover).round() as u8;
                out[o + 1] = (rgb[1] / cover).round() as u8;
                out[o + 2] = (rgb[0] / cover).round() as u8;
                out[o + 3] = (a * 255.0).round() as u8;
            }
        }
    }
    out
}

/// The Drop with a red dot ringed in white in its empty top-right corner:
/// the tray icon while the microphone is open for the wake word (S20), so
/// it shows with the panel and the companion hidden or busy too.
#[allow(dead_code)] // build.rs draws only the plain Drop
pub fn drop_bgra_listening(size: u32) -> Vec<u8> {
    let mut out = drop_bgra(size);
    let s = size as f64;
    let (cx, cy, r) = (s * 0.79, s * 0.21, s * 0.21);
    let ring = (s * 0.07).max(1.0);
    let n = 6;
    for py in 0..size {
        for px in 0..size {
            let (mut dot, mut rim) = (0.0f64, 0.0f64);
            for sy in 0..n {
                for sx in 0..n {
                    let x = px as f64 + (sx as f64 + 0.5) / n as f64;
                    let y = py as f64 + (sy as f64 + 0.5) / n as f64;
                    let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
                    if d <= r - ring {
                        dot += 1.0;
                    } else if d <= r {
                        rim += 1.0;
                    }
                }
            }
            if dot + rim == 0.0 {
                continue;
            }
            let a = (dot + rim) / (n * n) as f64;
            // Red inside, white rim (BGRA), laid over the Drop (straight alpha).
            let mix = |red: f64| (red * dot + 255.0 * rim) / (dot + rim);
            let fill = [mix(0x3b as f64), mix(0x30 as f64), mix(0xff as f64)];
            let o = ((py * size + px) * 4) as usize;
            let under = out[o + 3] as f64 / 255.0;
            let out_a = a + under * (1.0 - a);
            for (i, c) in fill.iter().enumerate() {
                let below = out[o + i] as f64;
                out[o + i] = ((c * a + below * under * (1.0 - a)) / out_a).round() as u8;
            }
            out[o + 3] = (out_a * 255.0).round() as u8;
        }
    }
    out
}
