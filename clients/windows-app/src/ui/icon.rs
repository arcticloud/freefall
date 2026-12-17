//! The Drop, Freefall's mark, rasterized in code at the exact pixel size
//! Windows asks for (16 px tray at 100 %, 24 at 150 %, 32 for Alt-Tab...),
//! so it is crisp at every DPI without shipping an .ico or a build step.
//! Same geometry and colours as `docs/favicon.svg` and macOS `DropMark`.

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
    let stops = [(0.0, [0xff, 0x9a, 0x6a]), (0.55, [0xff, 0x6a, 0x35]), (1.0, [0xe8, 0x53, 0x2b])];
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

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, HBITMAP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

    /// A Drop icon of `size` pixels. The caller owns it (DestroyIcon).
    pub fn drop_icon(size: u32) -> Option<HICON> {
        let px = super::drop_bgra(size);
        unsafe {
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size as i32,
                    biHeight: -(size as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let color: HBITMAP = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
            let mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
            let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
            let icon = CreateIconIndirect(&info).ok();
            let _ = DeleteObject(color.into());
            let _ = DeleteObject(mask.into());
            icon
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drop_fills_its_box_and_keeps_its_shape() {
        for size in [16u32, 20, 24, 32, 48, 64, 256] {
            let px = drop_bgra(size);
            assert_eq!(px.len(), (size * size * 4) as usize);
            let a = |x: u32, y: u32| px[((y * size + x) * 4 + 3) as usize];
            // Tip top-left, round body bottom-right, empty corners elsewhere.
            assert_eq!(a(size - 1, 0), 0, "top-right corner is empty at {size}");
            assert_eq!(a(0, size - 1), 0, "bottom-left corner is empty at {size}");
            assert_eq!(a(size * 6 / 10, size * 6 / 10), 255, "the body is solid at {size}");
            let covered = (0..size * size).filter(|i| px[(*i * 4 + 3) as usize] > 0).count() as f64;
            let ratio = covered / (size * size) as f64;
            assert!((0.45..0.8).contains(&ratio), "coverage {ratio} at {size}");
        }
    }

    #[test]
    fn edges_are_antialiased_and_colours_are_the_brand_orange() {
        let px = drop_bgra(32);
        let partial = px.chunks(4).filter(|p| p[3] > 0 && p[3] < 255).count();
        assert!(partial > 20, "soft edges, not jaggies ({partial})");
        // A solid body pixel away from the highlight: orange (R high, B low).
        let o = ((26 * 32 + 22) * 4) as usize;
        let (b, g, r) = (px[o], px[o + 1], px[o + 2]);
        assert!(r > 220 && g > 70 && g < 130 && b < 80, "{r} {g} {b}");
    }
}
