//! File and archive services, independent of presentation and input devices.
mod compound;
pub use compound::with_archive_cleanup;
mod delivery;
pub mod edit;
mod engine;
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

pub mod locale;
#[cfg(any(windows, target_os = "linux"))]
pub mod rar;
pub use locale::Language;

#[cfg(target_os = "linux")]
pub mod queue;
