//! Archive original images from Yandex Images and browse them offline.
//!
//! ```no_run
//! use yandex::{Config, archive};
//!
//! let config = Config::from_toml("limit = 25\noffline = true")?;
//! let report = archive("Macro photography nature", &config, &mut ())?;
//! println!("Saved {} originals", report.saved);
//! # Ok::<(), anyhow::Error>(())
//! ```
//!
//! The last argument is an [`Observer`]. The unit type ignores progress and
//! stops at a verification challenge; implement the trait to follow a run or
//! to continue it after a challenge.

mod archive;
mod config;
mod discovery;
pub mod evaluation;
mod gallery;
mod hex;
mod interrupt;
mod observer;
mod server;
mod storage;
mod transport;

pub use archive::{
    Report, Stop, archive, archive_saved_page, archive_similar, generate_offline, import_picture,
};
pub use config::{Config, Rejection, SearchFilters};
pub use discovery::SUPPORTED_DOMAINS;
pub use interrupt::Interrupt;
pub use observer::{Challenge, Observer, Outcome, Progress};
pub use server::serve;
pub use storage::FileRules;
