//! The confirmation pill's area while a question waits (U3-4). The overlay
//! publishes it every frame, inflated by a margin; the engine refuses to
//! move the pointer into it, or to press or scroll inside it, so the agent
//! cannot park the pointer on Yes and wait for the person's next click.
//! Same process: a plain static, no IPC.

use std::sync::Mutex;

/// `[left, top, right, bottom]`, screen pixels, right and bottom exclusive.
static AREA: Mutex<Option<[f64; 4]>> = Mutex::new(None);

/// The pill now covers `area` (already inflated), or no pill (`None`).
pub fn set(area: Option<[f64; 4]>) {
    *AREA.lock().unwrap_or_else(|e| e.into_inner()) = area;
}

/// The point is on or near the waiting pill.
pub fn covers(x: f64, y: f64) -> bool {
    AREA.lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|a| x >= a[0] && x < a[2] && y >= a[1] && y < a[3])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pill_area_is_off_limits_only_while_it_waits() {
        set(Some([100.0, 50.0, 400.0, 150.0]));
        assert!(covers(100.0, 50.0));
        assert!(covers(399.0, 149.0));
        assert!(!covers(400.0, 100.0));
        assert!(!covers(99.0, 100.0));
        set(None);
        assert!(!covers(200.0, 100.0));
    }
}
