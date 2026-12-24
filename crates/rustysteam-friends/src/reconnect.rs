//! When to connect again.
//!
//! ```text
//!              start               connected
//! Offline ------------> Connecting ----------> Online
//!    ^                   |  ^   |                 |
//!    | stop (any state)  |  |   | failed          | lost
//!    |                   |  |   v                 |
//!    |        rejected   |  +-- Backoff <---------+
//!    |                   |  retry                 | ended by Steam
//!    +---- Ended <-------+------------------------+
//! ```

use rand::RngExt;
use std::time::Duration;

const BASE_DELAY: Duration = Duration::from_secs(2);
const MAX_DELAY: Duration = Duration::from_secs(120);

/// Why no further attempt is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// Steam does not accept the login; the user has to sign in again.
    Rejected,
    /// The account logged on somewhere else with the same identity. Reconnecting would start
    /// a tug of war between the two.
    Replaced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectionState {
    #[default]
    Offline,
    /// `attempt` counts from 1.
    Connecting {
        attempt: u32,
    },
    Online,
    /// Waiting for `delay` before the attempt with this number.
    Backoff {
        attempt: u32,
        delay: Duration,
    },
    Ended(EndReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Start,
    Connected,
    /// A connection attempt failed, or an established connection broke.
    Lost,
    RetryDue,
    Ended(EndReason),
    Stop,
}

/// Pure state machine; `supervise` supplies the signals and the waiting.
#[derive(Debug, Default)]
pub struct ReconnectMachine {
    state: ConnectionState,
}

impl ReconnectMachine {
    pub fn state(&self) -> ConnectionState {
        self.state
    }

    /// Processes a signal and returns the new state. Signals that make no sense in the current
    /// state, such as a late timer, change nothing.
    pub fn signal(&mut self, signal: Signal) -> ConnectionState {
        use ConnectionState::*;
        self.state = match (self.state, signal) {
            (_, Signal::Stop) => Offline,
            (Offline | Ended(_), Signal::Start) => Connecting { attempt: 1 },
            (Connecting { .. }, Signal::Connected) => Online,
            (Connecting { attempt }, Signal::Lost) => backoff(attempt.saturating_add(1)),
            // The connection was fine, so start with a short delay again.
            (Online, Signal::Lost) => backoff(1),
            (Backoff { attempt, .. }, Signal::RetryDue) => Connecting { attempt },
            (Connecting { .. } | Online, Signal::Ended(reason)) => Ended(reason),
            (state, _) => state,
        };
        self.state
    }
}

/// Exponential delay with jitter, so that clients do not return in lockstep after an outage.
fn backoff(attempt: u32) -> ConnectionState {
    let exponent = attempt.saturating_sub(1).min(16);
    let bound = BASE_DELAY.saturating_mul(1 << exponent).min(MAX_DELAY);
    ConnectionState::Backoff {
        attempt,
        delay: bound.mul_f64(rand::rng().random_range(0.5..=1.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ConnectionState::*;

    fn delay(state: ConnectionState) -> Duration {
        match state {
            Backoff { delay, .. } => delay,
            other => panic!("expected a delay, got {other:?}"),
        }
    }

    #[test]
    fn delays_grow_until_connected() {
        let mut machine = ReconnectMachine::default();
        assert_eq!(machine.signal(Signal::Start), Connecting { attempt: 1 });
        for attempt in 2..40 {
            let waited = delay(machine.signal(Signal::Lost));
            let bound = BASE_DELAY
                .saturating_mul(1 << (attempt - 1).min(16))
                .min(MAX_DELAY);
            assert!(
                waited <= bound && waited >= bound / 2,
                "attempt {attempt}: {waited:?}"
            );
            assert_eq!(machine.signal(Signal::RetryDue), Connecting { attempt });
        }
        assert_eq!(machine.signal(Signal::Connected), Online);
        assert!(delay(machine.signal(Signal::Lost)) <= BASE_DELAY);
    }

    #[test]
    fn some_endings_are_final() {
        for reason in [EndReason::Rejected, EndReason::Replaced] {
            let mut machine = ReconnectMachine::default();
            machine.signal(Signal::Start);
            machine.signal(Signal::Connected);
            assert_eq!(machine.signal(Signal::Ended(reason)), Ended(reason));
            assert_eq!(machine.signal(Signal::RetryDue), Ended(reason));
            assert_eq!(machine.signal(Signal::Lost), Ended(reason));
            assert_eq!(machine.signal(Signal::Start), Connecting { attempt: 1 });
        }
    }

    #[test]
    fn stray_signals_are_ignored() {
        let mut machine = ReconnectMachine::default();
        for signal in [Signal::Connected, Signal::Lost, Signal::RetryDue] {
            assert_eq!(machine.signal(signal), Offline);
        }
        machine.signal(Signal::Start);
        assert_eq!(machine.signal(Signal::Start), Connecting { attempt: 1 });
        assert_eq!(machine.signal(Signal::RetryDue), Connecting { attempt: 1 });
        assert_eq!(machine.signal(Signal::Stop), Offline);
    }
}
