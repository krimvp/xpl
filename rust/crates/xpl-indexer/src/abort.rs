//! Rust only: what JavaScript's `AbortSignal` is to the indexer.
//!
//! The caller keeps one clone and calls `abort()`; the work holds another and asks `throw_if_aborted()` at
//! the places where TypeScript does. A git command that is running when the signal fires runs to its end
//! (TypeScript kills it); the check that follows it stops the work.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use xpl_core::Error;

/// The message of the `AbortError` that `signal.throwIfAborted()` throws.
pub const ABORT_MESSAGE: &str = "This operation was aborted";

#[derive(Clone, Debug, Default)]
pub struct AbortSignal {
    aborted: Arc<AtomicBool>,
}

impl AbortSignal {
    pub fn new() -> AbortSignal {
        AbortSignal::default()
    }

    /// `controller.abort()`.
    pub fn abort(&self) {
        self.aborted.store(true, Ordering::SeqCst);
    }

    pub fn aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
    }

    pub fn throw_if_aborted(&self) -> Result<(), Error> {
        if self.aborted() {
            return Err(Error::new(ABORT_MESSAGE));
        }
        Ok(())
    }
}

/// `signal?.throwIfAborted()`.
pub fn throw_if_aborted(signal: Option<&AbortSignal>) -> Result<(), Error> {
    match signal {
        Some(signal) => signal.throw_if_aborted(),
        None => Ok(()),
    }
}
