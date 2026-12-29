//! The derived completion trophy: a distinct local record, never one of the 54 stored
//! achievements, never counted in their totals or gamerscore, and never written to the
//! progress file. It unlocks only when all 54 base achievements are at 100%; its date is
//! the latest known base unlock date only when every base unlock has a known date,
//! otherwise it stays unknown (never invented).

use super::progress::Progress;
use super::WORTH;

/// Separate derived completion id (from the audited Indica achievements contract; not in
/// the 54-entry catalog and ignored if it ever appears in a progress file).
pub(crate) const COMPLETION_ID: u32 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Completion {
    pub(crate) id: u32,
    pub(crate) unlocked: bool,
    pub(crate) completed: usize,
    pub(crate) total: usize,
    /// Latest observed base unlock date when unlocked and every base date is known.
    pub(crate) date: Option<u64>,
}

pub(crate) fn derive(progress: &Progress) -> Completion {
    let mut completed = 0usize;
    let mut all_dates_known = true;
    let mut latest = 0u64;
    for entry in &progress.0 {
        if entry.unlocked() {
            completed += 1;
            match entry.date() {
                Some(at) => latest = latest.max(at),
                None => all_dates_known = false,
            }
        }
    }
    let unlocked = completed == WORTH.len();
    Completion {
        id: COMPLETION_ID,
        unlocked,
        completed,
        total: WORTH.len(),
        date: (unlocked && all_dates_known).then_some(latest),
    }
}
