//! Wall-clock gap detection for sleep and suspend recovery.
//!
//! This module owns the pure `clock_action` watchdog rule: a delayed timer
//! tick of five seconds or more indicates a gap in observation (for example,
//! machine sleep or process suspension) and prompts a reattach read unless the
//! wait deadline has already elapsed.

#![deny(clippy::arithmetic_side_effects)]

use core::time::Duration;

/// Minimum wall-clock jump between watchdog ticks that triggers reattachment.
pub const SLEEP_GAP_THRESHOLD: Duration = Duration::from_secs(5);

/// Minimum wall-clock jump in milliseconds (`5_000` ms).
pub const SLEEP_GAP_THRESHOLD_MS: i64 = 5_000;

/// Millisecond timestamp used for wall-clock deadline and sleep-gap checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimestampMs(i64);

impl TimestampMs {
    /// Wraps a millisecond timestamp value.
    pub const fn new(millis: i64) -> Self {
        Self(millis)
    }

    /// Returns the underlying timestamp in milliseconds.
    pub const fn as_millis(self) -> i64 {
        self.0
    }
}

/// Action requested by the local watchdog after comparing consecutive ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClockAction {
    /// Continue waiting normally.
    Wait,
    /// Reattach the event listener and perform an immediate read.
    Reattach,
    /// Stop waiting because the wall-clock deadline has been reached.
    Timeout,
}

/// Decides whether the watchdog should keep waiting, reattach after a clock
/// gap, or stop for timeout.
///
/// A wall-clock jump of at least [`SLEEP_GAP_THRESHOLD_MS`] triggers
/// [`ClockAction::Reattach`] unless `now` has already reached `deadline`.
/// Backward clock jumps saturate to zero and yield [`ClockAction::Wait`].
pub const fn clock_action(
    previous: TimestampMs,
    now: TimestampMs,
    deadline: TimestampMs,
) -> ClockAction {
    if now.0 >= deadline.0 {
        return ClockAction::Timeout;
    }
    if now.0.saturating_sub(previous.0) >= SLEEP_GAP_THRESHOLD_MS {
        ClockAction::Reattach
    } else {
        ClockAction::Wait
    }
}
