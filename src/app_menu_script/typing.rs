//! Keys a script types into the app: each a real `NSEvent` pressed and
//! released in the key window (else the front one), which routes it to
//! the view's `keyDown:` as it would one from the keyboard, so the input
//! method and every check after it see it.  The system's delivery to
//! the app is not exercised.
//!
//! `type:<text>` types the characters of the table below; `key:return`
//! presses Return.  A character outside the table fails the step.

use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSWindow};
use objc2_foundation::{NSPoint, NSProcessInfo, NSString};

/// The ANSI key code of `c`, for the characters a script may type.
fn key_code(c: char) -> Option<u16> {
    const LETTERS: [u16; 26] = [0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6];
    const DIGITS: [u16; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
    Some(match c {
        'a'..='z' => LETTERS[c as usize - 'a' as usize],
        '0'..='9' => DIGITS[c as usize - '0' as usize],
        ' ' => 49,
        '-' => 27,
        '.' => 47,
        '/' => 44,
        '\r' => 36,
        '\u{f705}' => 0x78, // NSF2FunctionKey, kVK_F2
        _ => return None,
    })
}

fn press(window: &NSWindow, c: char, code: u16) {
    let chars = NSString::from_str(&c.to_string());
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            kind,
            NSPoint::new(0.0, 0.0),
            if code == 0x78 { NSEventModifierFlags::Function } else { NSEventModifierFlags::empty() },
            NSProcessInfo::processInfo().systemUptime(),
            window.windowNumber(),
            None,
            &chars,
            &chars,
            false,
            code,
        );
        if let Some(event) = event {
            window.sendEvent(&event);
        }
    }
}

/// Type `text` into the app; false, typing nothing, when a character of
/// it has no key here or there is no window.
pub(super) fn type_text(text: &str, nsapp: &NSApplication) -> bool {
    let codes: Option<Vec<(char, u16)>> = text.chars().map(|c| key_code(c).map(|k| (c, k))).collect();
    let window = nsapp.keyWindow().or_else(|| nsapp.orderedWindows().firstObject());
    let (Some(codes), Some(window)) = (codes, window) else { return false };
    for (c, code) in codes {
        press(&window, c, code);
    }
    true
}

/// The AppKit character of a named key for a scripted press.
pub(super) fn named(key: &str) -> Option<&'static str> {
    match key {
        "return" => Some("\r"),
        "f2" => Some("\u{f705}"),
        _ => None,
    }
}
