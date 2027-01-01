//! Non-Windows implementations of the GUI hooks for NTFS-only features.
//! These hooks never start workers or mutate the file system.

use crate::{App, ToastKind};
use eframe::egui;
use spacetree_core::NodeId;

pub mod compress {
    #[derive(Default)]
    pub struct CompressState;

    impl CompressState {
        pub fn running(&self) -> bool {
            false
        }

        pub fn idle(&self) -> bool {
            true
        }

        pub fn tree_replaced(&mut self) {}
    }
}

pub mod live {
    use spacetree_core::NodeId;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    pub const FLASH: Duration = Duration::from_secs(3);

    #[derive(Default)]
    pub struct Live {
        pub recent: HashMap<NodeId, Instant>,
        pub applied: u64,
        pub unplaced: u64,
    }

    impl Live {
        pub fn active(&self) -> bool {
            false
        }

        pub fn stats(&self) -> (u64, u64) {
            (0, 0)
        }
    }
}

impl App {
    pub fn request_compress(&mut self, _: NodeId, _: bool) {
        self.toast("Сжатие LZX доступно только в Windows", ToastKind::Info);
    }

    pub fn poll_compress(&mut self) {}

    pub fn compress_dialogs(&mut self, _: &egui::Context) {}

    pub fn live_available(&self) -> bool {
        false
    }

    pub fn start_live(&mut self, _: &egui::Context) {}

    pub fn stop_live(&mut self) {}

    pub fn poll_live(&mut self, _: &egui::Context) {}
}
