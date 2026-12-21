//! Update policy shared by GPUI and the native updater callbacks.
#[cfg(all(native_updates, target_os = "macos"))]
#[path = "update/macos.rs"]
mod platform;
#[cfg(all(native_updates, windows))]
#[path = "update/windows.rs"]
mod platform;

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

static QUIT: AtomicBool = AtomicBool::new(false);
static BLOCKED: AtomicBool = AtomicBool::new(false);

pub const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest");

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub automatic: bool,
    pub last_check: Option<u64>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            automatic: true,
            last_check: None,
        }
    }
}

impl Preferences {
    fn due(&self, now: u64) -> bool {
        self.automatic
            && self
                .last_check
                .is_none_or(|last| last > now || now - last >= 86_400)
    }
}

// A native installer can ask to quit from a different thread. Claim the idle
// slot atomically, including the interval between the check and the OS handoff.
#[derive(Default)]
pub struct Gate {
    state: AtomicU8,
    waiting: AtomicBool,
}
pub static GATE: Gate = Gate {
    state: AtomicU8::new(Gate::IDLE),
    waiting: AtomicBool::new(false),
};

impl Gate {
    const IDLE: u8 = 0;
    const DOWNLOADING: u8 = 1;
    const INSTALLING: u8 = 2;

    fn transition(&self, from: u8, to: u8) -> bool {
        self.state
            .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub fn begin_download(&self) -> bool {
        let acquired = self.transition(Self::IDLE, Self::DOWNLOADING);
        self.waiting.store(!acquired, Ordering::Release);
        acquired
    }

    pub fn resume_pending(&self) -> bool {
        self.waiting.load(Ordering::Acquire) && self.state.load(Ordering::Acquire) == Self::IDLE
    }

    pub fn end_download(&self) {
        self.transition(Self::DOWNLOADING, Self::IDLE);
    }

    #[cfg(any(native_updates, test))]
    fn begin_install(&self) -> bool {
        self.transition(Self::IDLE, Self::INSTALLING)
    }

    #[cfg(any(native_updates, test))]
    fn cancel_install(&self) {
        self.transition(Self::INSTALLING, Self::IDLE);
    }

    pub fn installing(&self) -> bool {
        self.state.load(Ordering::Acquire) == Self::INSTALLING
    }
}

trait UpdateProvider {
    /// Returns true when the native framework accepted the request.
    fn check(&mut self, manual: bool) -> bool;
}

#[derive(Default)]
pub struct UpdateCoordinator {
    provider: Option<Box<dyn UpdateProvider>>,
}

impl UpdateCoordinator {
    pub fn start(&mut self) {
        #[cfg(native_updates)]
        if self.provider.is_none() {
            self.provider = platform::start();
        }
    }

    pub fn quit_requested(&self) -> bool {
        QUIT.load(Ordering::Acquire) && GATE.installing()
    }

    pub fn installation_blocked(&self) -> bool {
        BLOCKED.swap(false, Ordering::AcqRel)
    }

    pub fn available(&self) -> bool {
        self.provider.is_some()
    }

    pub fn check(&mut self, prefs: &mut Preferences, now: u64, manual: bool) -> bool {
        if GATE.installing() || !(manual || prefs.due(now)) {
            return false;
        }
        if self.provider.as_mut().is_some_and(|p| p.check(manual)) {
            prefs.last_check = Some(now);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabling_scheduled_checks_does_not_block_manual_checks() {
        let mut prefs: Preferences = serde_json::from_str("{}").unwrap();
        assert!(prefs.due(100));
        prefs.last_check = Some(100);
        assert!(!prefs.due(101));
        assert!(prefs.due(86500));
        prefs.automatic = false;
        let mut restored: Preferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert!(!restored.due(86500));
        let mut updates = UpdateCoordinator {
            provider: Some(Box::new(FakeProvider)),
        };
        assert!(!updates.check(&mut restored, 86500, false));
        assert!(updates.check(&mut restored, 86500, true));
        assert_eq!(restored.last_check, Some(86500));
    }

    struct FakeProvider;
    impl UpdateProvider for FakeProvider {
        fn check(&mut self, manual: bool) -> bool {
            manual
        }
    }

    #[test]
    fn install_and_download_are_exclusive_until_release() {
        let gate = Gate::default();
        assert!(gate.begin_download());
        assert!(!gate.begin_install());
        gate.end_download();
        assert!(gate.begin_install());
        assert!(!gate.begin_download());
        assert!(!gate.resume_pending());
        gate.cancel_install();
        assert!(gate.resume_pending());
        assert!(gate.begin_download());
        gate.end_download();
        assert!(!gate.resume_pending());
    }
}
