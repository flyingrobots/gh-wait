//! Operating-system adapters for wall-clock timing, bounded sleeps, watchdog
//! evaluation, and POSIX signal delivery (`SIGINT`, `SIGTERM`, `SIGCONT`).
//!
//! This module owns [`OsClock`] (backed by [`SystemTime`] for wall-clock
//! sleep-gap detection and `tokio::time::sleep` for bounded waits) and
//! [`OsSignal`] (backed by `tokio::signal::unix::Signal` on Unix).

use core::fmt;
use core::future::Future;
use core::pin::Pin;
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll};
use core::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use core::task::Waker;
#[cfg(unix)]
use std::sync::{Mutex, PoisonError};
#[cfg(unix)]
use tokio::signal::unix::{Signal, SignalKind, signal};

use gh_wait_domain::clock::{ClockAction, TimestampMs, clock_action};
use gh_wait_domain::listen::SleepPort;
use gh_wait_domain::ports::{ClockPort, SignalPort};

/// Wall-clock and timer adapter backed by [`SystemTime`] and
/// `tokio::time::sleep`.
///
/// Uses [`SystemTime::now`] rather than `Instant::now` so wall-clock jumps
/// across macOS and Linux machine sleep are observable by [`clock_action`].
#[derive(Debug, Clone, Copy, Default)]
pub struct OsClock;

impl OsClock {
    /// Creates a new [`OsClock`] adapter.
    pub const fn new() -> Self {
        Self
    }

    /// Converts a wall-clock [`SystemTime`] to UTC epoch milliseconds without
    /// panicking on pre-epoch or far-future timestamps.
    pub fn timestamp_from_system_time(time: SystemTime) -> TimestampMs {
        match time.duration_since(UNIX_EPOCH) {
            Ok(elapsed) => {
                let millis = i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX);
                TimestampMs::new(millis)
            }
            Err(before_epoch) => {
                let millis = i64::try_from(before_epoch.duration().as_millis()).unwrap_or(i64::MAX);
                TimestampMs::new(millis.saturating_neg())
            }
        }
    }

    /// Samples the current wall clock and evaluates [`clock_action`] against
    /// `previous` and `deadline`, returning `(now, action)`.
    pub fn watchdog_check(
        &self,
        previous: TimestampMs,
        deadline: TimestampMs,
    ) -> (TimestampMs, ClockAction) {
        let now = self.now();
        (now, clock_action(previous, now, deadline))
    }
}

/// Bounded sleep future returned by [`OsClock`].
pub struct OsSleep(Pin<Box<tokio::time::Sleep>>);

impl fmt::Debug for OsSleep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsSleep").finish_non_exhaustive()
    }
}

impl Future for OsSleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.0.as_mut().poll(cx)
    }
}

impl SleepPort for OsClock {
    type SleepFuture = OsSleep;

    fn sleep(&self, delay: Duration) -> Self::SleepFuture {
        OsSleep(Box::pin(tokio::time::sleep(delay)))
    }
}

impl ClockPort for OsClock {
    fn now(&self) -> TimestampMs {
        Self::timestamp_from_system_time(SystemTime::now())
    }
}

/// Failure while installing OS signal handlers for [`OsSignal`].
#[derive(Debug)]
pub struct OsSignalError {
    signal: &'static str,
    source: std::io::Error,
}

impl OsSignalError {
    /// Returns the POSIX signal name whose registration failed.
    pub const fn signal_name(&self) -> &'static str {
        self.signal
    }
}

impl fmt::Display for OsSignalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "failed to install {} handler: {}",
            self.signal, self.source
        )
    }
}

impl std::error::Error for OsSignalError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

#[cfg(unix)]
struct UnixSignals {
    sigint: Signal,
    sigterm: Signal,
    sigcont: Signal,
    interrupt_waker: Option<Waker>,
}

/// POSIX signal adapter delivering `SIGINT`/`SIGTERM` interrupts and `SIGCONT`
/// process-resume notifications.
///
/// Internally protects the Tokio signal receivers with a single mutex that is
/// only held for non-blocking `poll_recv` checks (never across blocking IO,
/// user callbacks, or another lock).
pub struct OsSignal {
    interrupted: AtomicBool,
    #[cfg(unix)]
    inner: Mutex<UnixSignals>,
}

impl fmt::Debug for OsSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsSignal")
            .field("interrupted", &self.interrupted.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl OsSignal {
    /// Installs handlers for `SIGINT`, `SIGTERM`, and `SIGCONT` on Unix.
    ///
    /// Must be called within the context of an active Tokio runtime with IO
    /// enabled.
    ///
    /// # Errors
    ///
    /// Returns [`OsSignalError`] if the operating system rejects registration
    /// for `SIGINT`, `SIGTERM`, or `SIGCONT`.
    pub fn install() -> Result<Self, OsSignalError> {
        #[cfg(unix)]
        {
            let sigint = signal(SignalKind::interrupt()).map_err(|source| OsSignalError {
                signal: "SIGINT",
                source,
            })?;
            let sigterm = signal(SignalKind::terminate()).map_err(|source| OsSignalError {
                signal: "SIGTERM",
                source,
            })?;
            let sigcont =
                signal(SignalKind::from_raw(libc::SIGCONT)).map_err(|source| OsSignalError {
                    signal: "SIGCONT",
                    source,
                })?;
            Ok(Self {
                interrupted: AtomicBool::new(false),
                inner: Mutex::new(UnixSignals {
                    sigint,
                    sigterm,
                    sigcont,
                    interrupt_waker: None,
                }),
            })
        }

        #[cfg(not(unix))]
        {
            Ok(Self {
                interrupted: AtomicBool::new(false),
            })
        }
    }
}

impl SignalPort for OsSignal {
    fn is_interrupted(&self) -> bool {
        if self.interrupted.load(Ordering::Acquire) {
            return true;
        }
        #[cfg(unix)]
        {
            let mut unix = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let waker = unix
                .interrupt_waker
                .clone()
                .unwrap_or_else(|| Waker::noop().clone());
            let mut cx = Context::from_waker(&waker);
            if matches!(unix.sigint.poll_recv(&mut cx), Poll::Ready(Some(())))
                || matches!(unix.sigterm.poll_recv(&mut cx), Poll::Ready(Some(())))
            {
                self.interrupted.store(true, Ordering::Release);
                unix.interrupt_waker = None;
                return true;
            }
        }
        false
    }

    fn poll_interrupted(&self, cx: &mut Context<'_>) -> Poll<()> {
        if self.interrupted.load(Ordering::Acquire) {
            return Poll::Ready(());
        }
        #[cfg(unix)]
        {
            let mut unix = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if matches!(unix.sigint.poll_recv(cx), Poll::Ready(Some(())))
                || matches!(unix.sigterm.poll_recv(cx), Poll::Ready(Some(())))
            {
                self.interrupted.store(true, Ordering::Release);
                unix.interrupt_waker = None;
                return Poll::Ready(());
            }
            unix.interrupt_waker = Some(cx.waker().clone());
        }
        #[cfg(not(unix))]
        let _ = cx;
        Poll::Pending
    }

    fn poll_resume(&self, cx: &mut Context<'_>) -> Poll<()> {
        #[cfg(unix)]
        {
            let mut unix = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            match unix.sigcont.poll_recv(cx) {
                Poll::Ready(Some(())) => Poll::Ready(()),
                Poll::Ready(None) | Poll::Pending => Poll::Pending,
            }
        }
        #[cfg(not(unix))]
        {
            let _ = cx;
            Poll::Pending
        }
    }
}
