//! Text from the system clipboard, for pasting into the console (Ctrl+V). Read only:
//! nothing is ever written to the clipboard, and the pasted text is never logged.
//!
//! Bevy's `ClipboardPlugin` is switched off in the game (engine/nvforever/src/main.rs), so
//! this reads the clipboard directly: the Win32 clipboard on Windows, nothing elsewhere.

/// The most characters the console's input line holds after a paste [design].
pub const INPUT_MAX: usize = 1000;

/// The clipboard's text, or `None` when it holds none (or cannot be opened, or this is neither
/// Windows nor Linux).
pub fn read_text() -> Option<String> {
    imp::read_text()
}

/// The text a paste adds to the input line: the first non-blank line of `raw` (a multi-line
/// paste keeps only that line, so no half-read script runs by accident [design]), without
/// control characters, backquotes (the key that closes the console) or characters the
/// game's text cannot hold, trimmed at the ends.
pub fn clean(raw: &str) -> String {
    let line = raw.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let kept: String = line.chars().filter(|c| !c.is_control() && *c != '`').collect();
    let kept: String = kept.chars().filter(|c| fnv_util::text::encodable(&c.to_string())).collect();
    kept.trim().to_string()
}

/// Adds the pasted text to `input` at its end (the console's only cursor), as one edit, up
/// to [`INPUT_MAX`] characters in all. Returns whether anything was added.
pub fn paste_into(input: &mut String, raw: &str) -> bool {
    let room = INPUT_MAX.saturating_sub(input.chars().count());
    let add: String = clean(raw).chars().take(room).collect();
    input.push_str(&add);
    !add.is_empty()
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    /// `CF_UNICODETEXT`.
    const UNICODE_TEXT: u32 = 13;
    /// Bytes read at most, however large the clipboard (UTF-16 units: half as many).
    const READ_MAX: usize = 1 << 20;

    pub fn read_text() -> Option<String> {
        // SAFETY: the clipboard is opened for this thread only while it is read and closed
        // on every path; the global block is locked while it is read, and no more than its
        // size is read, as UTF-16 units copied out before it is unlocked.
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let mut text = None;
            let h = GetClipboardData(UNICODE_TEXT);
            if !h.is_null() {
                let units = GlobalSize(h).min(READ_MAX) / 2;
                let p = GlobalLock(h) as *const u16;
                if !p.is_null() {
                    let all = std::slice::from_raw_parts(p, units);
                    let end = all.iter().position(|&u| u == 0).unwrap_or(units);
                    text = Some(String::from_utf16_lossy(&all[..end]));
                    GlobalUnlock(h);
                }
            }
            CloseClipboard();
            text
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    /// X11 and Wayland through `arboard` (the crate Bevy's clipboard uses): text only.
    pub fn read_text() -> Option<String> {
        arboard::Clipboard::new().ok()?.get_text().ok()
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    pub fn read_text() -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paste_keeps_the_first_line_without_control_characters() {
        assert_eq!(clean("player.additem f 5\r\nsecond"), "player.additem f 5");
        assert_eq!(clean("\n\n  tgm \n"), "tgm");
        assert_eq!(clean("a\tb\u{7}c`d"), "abcd");
        assert_eq!(clean(""), "");
    }

    #[test]
    fn a_paste_adds_at_the_end_up_to_the_cap() {
        let mut s = "set x to ".to_string();
        assert!(paste_into(&mut s, "5\n6"));
        assert_eq!(s, "set x to 5");
        let mut full = "a".repeat(INPUT_MAX - 2);
        assert!(paste_into(&mut full, "bcdef"));
        assert_eq!(full.chars().count(), INPUT_MAX);
        assert!(!paste_into(&mut full, "more"));
        let mut e = String::new();
        assert!(!paste_into(&mut e, "\n\n"));
    }
}
