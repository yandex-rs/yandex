//! Archive original images from Yandex Images and browse them offline.
//!
//! ```no_run
//! use yandex::{Config, archive};
//!
//! let config = Config::from_toml("limit = 25\noffline = true")?;
//! let report = archive("Macro photography nature", &config)?;
//! println!("Saved {} originals", report.saved);
//! # Ok::<(), anyhow::Error>(())
//! ```

mod archive;
mod config;
mod discovery;
pub mod evaluation;
mod gallery;
mod interrupt;
mod server;
mod storage;
mod transport;

pub use archive::{
    Challenge, Outcome, Progress, Report, Stop, archive, archive_saved_page,
    archive_saved_similar_page, archive_similar, archive_similar_to_file,
    archive_with_challenge_retry, archive_with_progress, generate_offline, import_picture,
};
pub use config::{Config, Rejection, SearchFilters};
pub use discovery::SUPPORTED_DOMAINS;
pub use interrupt::Interrupt;
pub use server::serve;
pub use storage::FileRules;
