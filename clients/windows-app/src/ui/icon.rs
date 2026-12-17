//! The Drop, Freefall's mark, rasterized in code at the exact pixel size
//! Windows asks for (16 px tray at 100 %, 24 at 150 %, 32 for Alt-Tab...),
//! so it is crisp at every DPI. build.rs draws the exe's .ico from the same
//! code (`dropmark.rs`).
//! Same geometry and colours as `docs/favicon.svg` and macOS `DropMark`.

include!("dropmark.rs");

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
