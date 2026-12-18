//! WinSparkle 0.9.4 C ABI. Its callbacks run outside GPUI's main thread.
#![allow(unsafe_code)]
use super::{GATE, UpdateProvider};
use std::ffi::{CStr, c_char, c_int};
use std::sync::atomic::Ordering;

unsafe extern "C" {
    fn win_sparkle_set_app_details(company: *const u16, name: *const u16, version: *const u16);
    fn win_sparkle_set_appcast_url(url: *const c_char);
    fn win_sparkle_set_eddsa_public_key(key: *const c_char) -> c_int;
    fn win_sparkle_set_automatic_check_for_updates(enabled: c_int);
    fn win_sparkle_set_can_shutdown_callback(callback: extern "C" fn() -> c_int);
    fn win_sparkle_set_shutdown_request_callback(callback: extern "C" fn());
    fn win_sparkle_set_update_dismissed_callback(callback: extern "C" fn());
    fn win_sparkle_init();
    fn win_sparkle_check_update_with_ui();
    fn win_sparkle_check_update_without_ui();
    fn win_sparkle_cleanup();
}

extern "C" fn can_shutdown() -> c_int {
    if GATE.begin_install() {
        1
    } else {
        super::BLOCKED.store(true, Ordering::Release);
        0
    }
}

extern "C" fn request_shutdown() {
    super::QUIT.store(true, Ordering::Release);
}

// A failed installer launch leaves the dialog open. WinSparkle only sends
// dismissal for a user close, never for a successful installer handoff.
extern "C" fn dismissed() {
    GATE.cancel_install();
}

struct WinSparkle;

pub(super) fn start() -> Option<Box<dyn UpdateProvider>> {
    let name: Vec<_> = "Gilgamesh\0".encode_utf16().collect();
    let version: Vec<_> = concat!(env!("CARGO_PKG_VERSION"), "\0")
        .encode_utf16()
        .collect();
    let feed = CStr::from_bytes_with_nul(
        concat!(
            env!("CARGO_PKG_REPOSITORY"),
            "/releases/latest/download/appcast-windows.xml\0"
        )
        .as_bytes(),
    )
    .ok()?;
    let key =
        CStr::from_bytes_with_nul(concat!(env!("GILGAMESH_UPDATE_PUBLIC_KEY"), "\0").as_bytes())
            .ok()?;
    // SAFETY: Configuration is copied by the DLL before initialization. Strings
    // are NUL terminated and callback functions and their atomics live forever.
    unsafe {
        win_sparkle_set_app_details(name.as_ptr(), name.as_ptr(), version.as_ptr());
        if win_sparkle_set_eddsa_public_key(key.as_ptr()) != 1 {
            return None;
        }
        win_sparkle_set_appcast_url(feed.as_ptr());
        win_sparkle_set_automatic_check_for_updates(0);
        win_sparkle_set_can_shutdown_callback(can_shutdown);
        win_sparkle_set_shutdown_request_callback(request_shutdown);
        win_sparkle_set_update_dismissed_callback(dismissed);
        win_sparkle_init();
    }
    Some(Box::new(WinSparkle))
}

impl UpdateProvider for WinSparkle {
    fn check(&mut self, manual: bool) -> bool {
        // SAFETY: Only this initialized, main-thread owner invokes checks.
        unsafe {
            if manual {
                win_sparkle_check_update_with_ui();
            } else {
                win_sparkle_check_update_without_ui();
            }
        }
        true
    }
}

impl Drop for WinSparkle {
    fn drop(&mut self) {
        // SAFETY: Our only owner pairs initialization with one cleanup.
        unsafe { win_sparkle_cleanup() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win_sparkle_denies_busy_exit_then_releases_a_cancelled_install() {
        assert!(GATE.begin_download());
        assert_eq!(can_shutdown(), 0);
        assert!(super::super::BLOCKED.swap(false, Ordering::AcqRel));
        GATE.end_download();
        assert_eq!(can_shutdown(), 1);
        assert!(!GATE.begin_download());
        dismissed();
        assert!(GATE.resume_pending());
        assert!(GATE.begin_download());
        GATE.end_download();
    }
}
