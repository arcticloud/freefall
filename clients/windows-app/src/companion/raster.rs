// Companion art to pixels, pure Rust: the exe's icon (build.rs) and the tray
// icon (ui/icon.rs) are the Heffy mark drawn at the exact pixel size Windows
// asks for, so they stay crisp at every DPI. Needs `geom.rs` in scope.

/// One shape to paint: path, fill, stroke (colour, width in box units).
pub struct Paint {
    pub segs: Vec<Seg>,
    pub fill: Option<[u8; 4]>,
    pub stroke: Option<([u8; 4], f64)>,
}

struct Prepared {
    edges: Vec<(f64, f64, f64, f64)>,
    fill_edges: Vec<(f64, f64, f64, f64)>,
    fill: Option<[f64; 4]>,
    stroke: Option<([f64; 4], f64)>,
    bbox: (f64, f64, f64, f64),
}

fn lin(c: [u8; 4]) -> [f64; 4] {
    [c[0] as f64, c[1] as f64, c[2] as f64, c[3] as f64 / 255.0]
}

fn seg_dist2(px: f64, py: f64, e: &(f64, f64, f64, f64)) -> f64 {
    let (x1, y1, x2, y2) = *e;
    let (dx, dy) = (x2 - x1, y2 - y1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 { (((px - x1) * dx + (py - y1) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    let (qx, qy) = (x1 + t * dx - px, y1 + t * dy - py);
    qx * qx + qy * qy
}

/// `shapes` (in a `box_w` x `box_h` space, painted in order) scaled to fit
/// `size` x `size` pixels, centred: top-down rows, BGRA with straight alpha
/// (what a 32-bit icon DIB wants). `n` x `n` samples per pixel.
pub fn rasterize(shapes: &[Paint], box_w: f64, box_h: f64, size: u32, n: u32) -> Vec<u8> {
    let k = size as f64 / box_w.max(box_h);
    let (ox, oy) = ((size as f64 - box_w * k) / 2.0, (size as f64 - box_h * k) / 2.0);
    let prepared: Vec<Prepared> = shapes
        .iter()
        .map(|s| {
            // Stroke edges follow the path; fill edges close every subpath
            // on its own, as SVG and Direct2D fill an open figure.
            let mut edges = Vec::new();
            let mut fill_edges = Vec::new();
            let mut bbox = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for (poly, closed) in flatten(&s.segs, 0.6 / k) {
                let pts: Vec<(f64, f64)> = poly.iter().map(|p| (p.0 * k + ox, p.1 * k + oy)).collect();
                for w in pts.windows(2) {
                    let (a, b) = (w[0], w[1]);
                    edges.push((a.0, a.1, b.0, b.1));
                    fill_edges.push((a.0, a.1, b.0, b.1));
                    bbox = (bbox.0.min(a.0).min(b.0), bbox.1.min(a.1).min(b.1), bbox.2.max(a.0).max(b.0), bbox.3.max(a.1).max(b.1));
                }
                if let (Some(&first), Some(&last)) = (pts.first(), pts.last()) {
                    if first != last {
                        fill_edges.push((last.0, last.1, first.0, first.1));
                        if closed {
                            edges.push((last.0, last.1, first.0, first.1));
                        }
                    }
                }
            }
            let half = s.stroke.map_or(0.0, |(_, w)| w * k / 2.0);
            Prepared {
                edges,
                fill_edges,
                fill: s.fill.map(lin),
                stroke: s.stroke.map(|(c, w)| (lin(c), w * k / 2.0)),
                bbox: (bbox.0 - half, bbox.1 - half, bbox.2 + half, bbox.3 + half),
            }
        })
        .collect();
    let n = n.max(1);
    let mut out = vec![0u8; (size * size * 4) as usize];
    for py in 0..size {
        for px in 0..size {
            // Premultiplied sum over the samples.
            let mut acc = [0.0f64; 4];
            for sy in 0..n {
                for sx in 0..n {
                    let x = px as f64 + (sx as f64 + 0.5) / n as f64;
                    let y = py as f64 + (sy as f64 + 0.5) / n as f64;
                    let mut c = [0.0f64; 4]; // premultiplied
                    for p in &prepared {
                        if x < p.bbox.0 || x > p.bbox.2 || y < p.bbox.1 || y > p.bbox.3 {
                            continue;
                        }
                        let mut layer: Option<[f64; 4]> = None;
                        if let Some(f) = p.fill {
                            let mut wind = 0i32;
                            for e in &p.fill_edges {
                                let (x1, y1, x2, y2) = *e;
                                if (y1 <= y) != (y2 <= y) {
                                    let cx = x1 + (y - y1) * (x2 - x1) / (y2 - y1);
                                    if x < cx {
                                        wind += if y2 > y1 { 1 } else { -1 };
                                    }
                                }
                            }
                            if wind != 0 {
                                layer = Some(f);
                            }
                        }
                        if let Some((sc, half)) = p.stroke {
                            let h2 = half * half;
                            if p.edges.iter().any(|e| seg_dist2(x, y, e) <= h2) {
                                layer = Some(sc);
                            }
                        }
                        if let Some(l) = layer {
                            let a = l[3];
                            for i in 0..3 {
                                c[i] = l[i] * a + c[i] * (1.0 - a);
                            }
                            c[3] = a + c[3] * (1.0 - a);
                        }
                    }
                    for i in 0..4 {
                        acc[i] += c[i];
                    }
                }
            }
            let m = (n * n) as f64;
            let a = acc[3] / m;
            if a > 0.0 {
                let o = ((py * size + px) * 4) as usize;
                // RGB -> BGR, back to straight alpha.
                out[o] = (acc[2] / m / a).round().clamp(0.0, 255.0) as u8;
                out[o + 1] = (acc[1] / m / a).round().clamp(0.0, 255.0) as u8;
                out[o + 2] = (acc[0] / m / a).round().clamp(0.0, 255.0) as u8;
                out[o + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// A red dot ringed in white laid over `px` (BGRA, straight alpha) in its
/// top-right corner: the tray icon while the microphone is open for the wake
/// word (S20), so it shows with the panel and the companion hidden or busy too.
pub fn listening_dot(px: &mut [u8], size: u32) {
    let s = size as f64;
    let (cx, cy, r) = (s * 0.79, s * 0.21, s * 0.21);
    let ring = (s * 0.07).max(1.0);
    let n = 6;
    for py in 0..size {
        for qx in 0..size {
            let (mut dot, mut rim) = (0.0f64, 0.0f64);
            for sy in 0..n {
                for sx in 0..n {
                    let x = qx as f64 + (sx as f64 + 0.5) / n as f64;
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
            // Red inside, white rim (BGRA), laid over the mark (straight alpha).
            let mix = |red: f64| (red * dot + 255.0 * rim) / (dot + rim);
            let fill = [mix(0x3b as f64), mix(0x30 as f64), mix(0xff as f64)];
            let o = ((py * size + qx) * 4) as usize;
            let under = px[o + 3] as f64 / 255.0;
            let out_a = a + under * (1.0 - a);
            for (i, c) in fill.iter().enumerate() {
                let below = px[o + i] as f64;
                px[o + i] = ((c * a + below * under * (1.0 - a)) / out_a).round() as u8;
            }
            px[o + 3] = (out_a * 255.0).round() as u8;
        }
    }
}
