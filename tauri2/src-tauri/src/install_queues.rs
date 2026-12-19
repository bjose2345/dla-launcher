//! Downloads from the Archive and installs from this PC run in two queues
//! that see and wake each other (ADR 0107): an add-on queued in one waits
//! while its base installs in the other, and goes on once that ends.

use std::sync::{Arc, OnceLock, Weak};

use dla_application::addons::InstallsUnderWay;

#[cfg(desktop)]
use crate::delivery::DeliveryController;
use crate::scan_installs::ScanInstallController;

/// Both queues, set once each is built. Weak, so neither keeps the other.
#[derive(Default)]
pub struct InstallQueues {
    scanner: OnceLock<Weak<ScanInstallController>>,
    #[cfg(desktop)]
    delivery: OnceLock<Weak<DeliveryController>>,
}

impl InstallQueues {
    pub fn set_scanner(&self, scanner: &Arc<ScanInstallController>) {
        let _ = self.scanner.set(Arc::downgrade(scanner));
    }

    #[cfg(desktop)]
    pub fn set_delivery(&self, delivery: &Arc<DeliveryController>) {
        let _ = self.delivery.set(Arc::downgrade(delivery));
    }

    /// An install from this PC ended or left the queue.
    pub fn scanner_changed(&self) {
        #[cfg(desktop)]
        if let Some(delivery) = self.delivery.get().and_then(Weak::upgrade) {
            delivery.wake();
        }
    }

    /// A download ended or left the queue.
    pub fn delivery_changed(&self) {
        if let Some(scanner) = self.scanner.get().and_then(Weak::upgrade) {
            scanner.wake();
        }
    }
}

impl InstallsUnderWay for InstallQueues {
    fn installing(&self, work_code: &str) -> bool {
        self.scanner
            .get()
            .and_then(Weak::upgrade)
            .is_some_and(|scanner| scanner.installing(work_code))
    }
}
