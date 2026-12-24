//! The life of a chunk.
//!
//! ```text
//!            start            complete
//! Pending ----------> Active ----------> Done
//!    ^                  |                  |
//!    | wake             | fail             | reopen (file checksum mismatch)
//!    |                  v                  |
//!    +--------------- Waiting              |
//!    +-------------------------------------+
//!                       (fail with no attempts left: Failed)
//! ```

use crate::error::{CdnError, Result};
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkState {
    Pending,
    /// Being downloaded or written.
    Active,
    /// Failed, sitting out the retry delay.
    Waiting,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    state: ChunkState,
    attempts: u32,
}

/// Tracks all chunks of a download. Every transition outside the diagram is an error.
#[derive(Debug)]
pub struct ChunkTracker {
    entries: Vec<Entry>,
    queue: VecDeque<usize>,
    done: usize,
    max_attempts: u32,
}

impl ChunkTracker {
    /// `finished` tells for each chunk whether an earlier run has already stored it.
    pub fn new(finished: impl IntoIterator<Item = bool>, max_attempts: u32) -> Self {
        let entries: Vec<_> = finished
            .into_iter()
            .map(|finished| Entry {
                state: if finished {
                    ChunkState::Done
                } else {
                    ChunkState::Pending
                },
                attempts: 0,
            })
            .collect();
        let queue: VecDeque<_> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.state == ChunkState::Pending)
            .map(|(index, _)| index)
            .collect();
        Self {
            done: entries.len() - queue.len(),
            entries,
            queue,
            max_attempts: max_attempts.max(1),
        }
    }

    fn transition(&mut self, index: usize, from: ChunkState, to: ChunkState) -> Result<&mut Entry> {
        let entry = self.entries.get_mut(index).ok_or(CdnError::State)?;
        if entry.state != from {
            return Err(CdnError::State);
        }
        entry.state = to;
        Ok(entry)
    }

    pub fn state(&self, index: usize) -> Option<ChunkState> {
        self.entries.get(index).map(|entry| entry.state)
    }

    /// Takes the next pending chunk.
    pub fn start(&mut self) -> Result<Option<usize>> {
        let Some(index) = self.queue.pop_front() else {
            return Ok(None);
        };
        self.transition(index, ChunkState::Pending, ChunkState::Active)?;
        Ok(Some(index))
    }

    pub fn complete(&mut self, index: usize) -> Result<()> {
        self.transition(index, ChunkState::Active, ChunkState::Done)?;
        self.done += 1;
        Ok(())
    }

    /// Records a failure. Returns the number of attempts so far, or `None` if that was the last.
    pub fn fail(&mut self, index: usize) -> Result<Option<u32>> {
        let max_attempts = self.max_attempts;
        let entry = self.transition(index, ChunkState::Active, ChunkState::Waiting)?;
        entry.attempts += 1;
        if entry.attempts >= max_attempts {
            entry.state = ChunkState::Failed;
            return Ok(None);
        }
        Ok(Some(entry.attempts))
    }

    /// Ends the retry delay.
    pub fn wake(&mut self, index: usize) -> Result<()> {
        self.transition(index, ChunkState::Waiting, ChunkState::Pending)?;
        self.queue.push_back(index);
        Ok(())
    }

    /// Schedules a stored chunk again because the file it belongs to turned out damaged.
    pub fn reopen(&mut self, index: usize) -> Result<()> {
        let entry = self.transition(index, ChunkState::Done, ChunkState::Pending)?;
        entry.attempts = 0;
        self.done -= 1;
        self.queue.push_back(index);
        Ok(())
    }

    pub fn is_finished(&self) -> bool {
        self.done == self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_path() -> Result<()> {
        let mut tracker = ChunkTracker::new([false, true, false], 3);
        assert_eq!(tracker.start()?, Some(0));
        assert_eq!(
            tracker.start()?,
            Some(2),
            "finished chunks are not repeated"
        );
        assert_eq!(tracker.start()?, None);
        tracker.complete(2)?;
        assert!(!tracker.is_finished());
        tracker.complete(0)?;
        assert!(tracker.is_finished());
        Ok(())
    }

    #[test]
    fn retries_are_limited() -> Result<()> {
        let mut tracker = ChunkTracker::new([false], 2);
        tracker.start()?;
        assert_eq!(tracker.fail(0)?, Some(1));
        assert_eq!(tracker.start()?, None, "not before the delay is over");
        tracker.wake(0)?;
        assert_eq!(tracker.start()?, Some(0));
        assert_eq!(tracker.fail(0)?, None);
        assert_eq!(tracker.state(0), Some(ChunkState::Failed));
        assert!(!tracker.is_finished());
        Ok(())
    }

    #[test]
    fn reopened_chunks_get_new_attempts() -> Result<()> {
        let mut tracker = ChunkTracker::new([false], 2);
        tracker.start()?;
        tracker.fail(0)?;
        tracker.wake(0)?;
        tracker.start()?;
        tracker.complete(0)?;
        tracker.reopen(0)?;
        assert!(!tracker.is_finished());
        tracker.start()?;
        assert_eq!(tracker.fail(0)?, Some(1));
        Ok(())
    }

    #[test]
    fn invalid_transitions_are_errors() -> Result<()> {
        let mut tracker = ChunkTracker::new([false, true], 2);
        assert!(tracker.complete(0).is_err());
        assert!(tracker.fail(0).is_err());
        assert!(tracker.wake(0).is_err());
        assert!(tracker.reopen(0).is_err());
        assert!(tracker.complete(1).is_err());
        assert!(tracker.complete(9).is_err());
        tracker.start()?;
        tracker.complete(0)?;
        assert!(tracker.complete(0).is_err());
        Ok(())
    }

    #[test]
    fn nothing_to_do_is_finished() {
        assert!(ChunkTracker::new([], 1).is_finished());
        assert!(ChunkTracker::new([true, true], 1).is_finished());
    }
}
