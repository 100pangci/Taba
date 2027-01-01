//! File and archive services, independent of presentation and input devices.
mod compound;
pub use compound::with_archive_cleanup;
mod delivery;
pub mod edit;
mod engine;
#[cfg(feature = "integration")]
pub mod integration;
pub mod manage;
mod model;
mod paths;
mod rar_group;
mod salvage;
pub mod transfer;
pub use salvage::{SalvageItem, SalvageStatus, salvage};
mod stage;
mod task;
pub use engine::{EngineSupport, FormatSupport};
pub use engine::{backend_path, engine_support, list, seven_probe, test};
pub use model::*;
pub use paths::*;
use stage::Stage;
pub use task::*;
pub const NAME: &str = "Taba";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
mod extract;
pub use extract::*;
mod nav;
mod nested;
pub use nested::*;
mod stats;
pub use nav::*;
mod create;
pub use create::*;
mod digest;
pub use digest::*;
mod modify;
mod update;
pub use modify::*;
pub use update::*;
mod preview;
pub use preview::*;
pub mod viewer;

pub mod locale;
#[cfg(any(windows, target_os = "linux"))]
pub mod rar;
pub use locale::Language;

pub mod queue;

#[cfg(all(test, target_os = "linux"))]
fn lease_test_in_child() -> bool {
    // Parallel tests spawning children can inherit every open descriptor
    // between fork and exec, including those marked CLOEXEC. Isolate the
    // assertion that the last close permits immediate exclusive leasing.
    const CHILD: &str = "TABA_ISOLATED_LEASE_TEST";
    if std::env::var_os(CHILD).is_none() {
        let name = std::thread::current().name().unwrap().to_owned();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{result:?}"
        );
        return true;
    }
    false
}
