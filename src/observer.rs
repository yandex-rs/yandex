//! What a running archive tells its caller, and what it asks back.

use std::fmt;

use url::Url;

/// Follows a run and decides what to do at a verification challenge.
///
/// Every method has a default, so implement only what you need. The unit type
/// `()` ignores progress and stops at the first challenge.
pub trait Observer {
    /// A synchronous progress update. HTTP redirects do not emit extra events.
    fn progress(&mut self, event: Progress) {
        let _ = event;
    }

    /// Return `true` to repeat the blocked request with the same HTTP client,
    /// for example after the user solved the CAPTCHA, or `false` to stop with
    /// the [`Challenge`] as the error. A request is repeated at most three
    /// times. The crate never reads browser cookies or automates verification.
    fn retry_challenge(&mut self, challenge: &Challenge) -> bool {
        let _ = challenge;
        false
    }
}

impl Observer for () {}

/// A progress update for reading a results page or processing its originals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Progress {
    ReadingSavedPage,
    FetchingPage {
        page: usize,
        max_pages: usize,
    },
    FetchingOriginal {
        attempt: usize,
        limit: usize,
    },
    PageProcessed {
        page: usize,
        originals: usize,
        already_archived: usize,
        attempted: usize,
    },
    /// The image viewer had no related images, so the run continues with
    /// reverse image search.
    UsingReverseSearch,
    /// The image is being uploaded for a reverse image search.
    UploadingImage,
    /// An attempted original finished with this outcome.
    OriginalDone {
        attempt: usize,
        limit: usize,
        outcome: Outcome,
    },
}

/// What happened to one attempted original.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// Retained under `images/`.
    Saved,
    /// Retained under `review/`.
    Review,
    /// Recorded without keeping the bytes.
    Discarded,
    /// Identical bytes were already archived under another URL.
    Duplicate,
    /// The download failed or the bytes were not a supported image.
    Unavailable,
}

/// Yandex returned a challenge. Existing archive files and the index are preserved.
#[derive(Debug)]
pub struct Challenge {
    /// The final Yandex challenge URL, or the Yandex page hosting an inline challenge.
    /// It may contain temporary verification state; do not share or publish it.
    pub url: Url,
    /// Whether a browser-saved results page can replace the blocked listing.
    pub can_import_results: bool,
}

impl fmt::Display for Challenge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Yandex requires verification. Completed work was preserved.\n\
             Open this link in your browser to complete the CAPTCHA:\n  {}\n\
             Browser verification may not carry over to this HTTP client.",
            self.url
        )
    }
}

impl std::error::Error for Challenge {}
