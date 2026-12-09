//! A turn of a mouse wheel a script plays into the app: a scroll-wheel
//! `CGEvent` in lines, made in the process and never posted to the
//! system, turned into an `NSEvent` and sent to the key window (else
//! the front one), which routes it to the view's `scrollWheel:` as it
//! would one from a mouse.  So the conversion from AppKit's delta to
//! what the core is sent is the real one; the system's delivery is not
//! exercised, and no permission is asked for.
//!
//! `wheel:<lines>`: positive turns the wheel toward the user's view of
//! "up", the delta a mouse reports for showing what is above.

use core_graphics::event::{CGEvent, CGScrollEventUnit, ScrollEventUnit};
use core_graphics::geometry::CGPoint;
use foreign_types::ForeignType;
use objc2::encode::{Encoding, RefEncode};
use objc2::rc::Retained;
use objc2::{msg_send, ClassType, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSEvent, NSScreen};

use crate::lx_event;

/// A `CGEventRef` as the Objective-C runtime spells it.
#[repr(C)]
struct OpaqueCGEvent {
    _private: [u8; 0],
}

// SAFETY: the encoding AppKit declares for a `CGEventRef` argument.
unsafe impl RefEncode for OpaqueCGEvent {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CGEvent", &[]));
}

unsafe extern "C" {
    // CoreGraphics; the binding crate offers it only behind a feature
    fn CGEventCreateScrollWheelEvent2(
        source: *const std::ffi::c_void,
        units: CGScrollEventUnit,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> core_graphics::sys::CGEventRef;
}

/// One window-local point, in points from the bottom left, that is in
/// the window whether AppKit reads the event's location as the window's
/// or as the screen's: an event made from a `CGEvent` may come with no
/// window, and then its location is the screen's.
fn spot(origin: f64, size: f64) -> Option<f64> {
    let (lo, hi) = (0f64.max(-origin), size.min(size - origin));
    (lo < hi).then_some((lo + hi) * 0.5)
}

/// Turn the wheel `lines` over the key window; false when there is no
/// window, no spot in it or no event.
pub(super) fn turn(lines: i32, nsapp: &NSApplication) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let window = nsapp.keyWindow().or_else(|| nsapp.orderedWindows().firstObject());
    let Some(window) = window else { return false };
    let Some(primary) = NSScreen::screens(mtm).firstObject() else { return false };
    let f = window.frame();
    let (Some(px), Some(py)) = (spot(f.origin.x, f.size.width), spot(f.origin.y, f.size.height)) else {
        return false;
    };
    // SAFETY: a null source is allowed; the event is owned from here on
    let event = unsafe {
        let raw = CGEventCreateScrollWheelEvent2(std::ptr::null(), ScrollEventUnit::LINE, 1, lines, 0, 0);
        if raw.is_null() {
            return false;
        }
        CGEvent::from_ptr(raw)
    };
    // the global display space has its origin at the primary screen's
    // top left, y down
    let screen_h = primary.frame().size.height;
    event.set_location(CGPoint::new(f.origin.x + px, screen_h - (f.origin.y + py)));
    let cg = event.as_ptr().cast::<OpaqueCGEvent>();
    // SAFETY: `cg` is a live scroll-wheel event, held by `event` for
    // the length of the call; AppKit copies what it needs.
    let ns: Option<Retained<NSEvent>> = unsafe { msg_send![NSEvent::class(), eventWithCGEvent: cg] };
    let Some(ns) = ns else { return false };
    let at = ns.locationInWindow();
    lx_event!(
        "DEV_MENU_WHEEL",
        "a wheel turn sent to the window",
        lines = lines,
        delta_y = ns.deltaY(),
        scrolling_delta_y = ns.scrollingDeltaY(),
        precise = ns.hasPreciseScrollingDeltas() as u32,
        inverted = ns.isDirectionInvertedFromDevice() as u32,
        with_window = ns.window(mtm).is_some() as u32,
        at = format!("{:.0},{:.0}", at.x, at.y),
        window = window.windowNumber()
    );
    window.sendEvent(&ns);
    true
}

#[cfg(test)]
mod tests {
    use super::spot;

    #[test]
    fn a_spot_is_in_the_window_read_either_way() {
        for (origin, size) in [(100.0, 900.0), (0.0, 400.0), (-50.0, 300.0), (850.0, 900.0)] {
            let p = spot(origin, size).unwrap();
            assert!((0.0..=size).contains(&p), "{origin} {size}");
            assert!((0.0..=size).contains(&(origin + p)), "{origin} {size}");
        }
        assert_eq!(spot(900.0, 900.0), None);
    }
}
