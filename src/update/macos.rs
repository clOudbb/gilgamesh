//! Only the GPUI main thread constructs the provider and invokes Sparkle.
#![allow(unsafe_code)]
use super::{GATE, UpdateProvider};
use std::ffi::c_int;

unsafe extern "C" {
    fn gilgamesh_updater_start(install: extern "C" fn() -> c_int, cancel: extern "C" fn())
    -> c_int;
    fn gilgamesh_updater_check(manual: c_int) -> c_int;
}
extern "C" fn install() -> c_int {
    GATE.begin_install().into()
}
extern "C" fn cancel() {
    GATE.cancel_install();
}

struct Sparkle;

pub(super) fn start() -> Option<Box<dyn UpdateProvider>> {
    // SAFETY: Called once on the main thread. Both callbacks and the atomic
    // gate have process lifetime. No view, window or Rust pointer crosses FFI.
    let started = unsafe { gilgamesh_updater_start(install, cancel) };
    (started != 0).then(|| Box::new(Sparkle) as Box<dyn UpdateProvider>)
}

impl UpdateProvider for Sparkle {
    fn check(&mut self, manual: bool) -> bool {
        // SAFETY: Only created after successful setup. The updater remains
        // retained by the bridge and this call runs on the AppKit main thread.
        unsafe { gilgamesh_updater_check(manual.into()) != 0 }
    }
}
