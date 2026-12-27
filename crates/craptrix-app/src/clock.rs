//! Keeping steady time.

use std::{
    thread,
    time::{Duration, Instant},
};

/// Fires at fixed intervals without drifting.
pub struct Ticker {
    next: Instant,
    period: Duration,
}

impl Ticker {
    pub fn new(first: Instant, period: Duration) -> Self {
        Self {
            next: first,
            period,
        }
    }

    /// Sleeps until the next tick and returns when that was due. Ticks that were missed entirely are
    /// skipped, so that a stall isn't followed by a burst and the phase holds.
    pub fn wait(&mut self) -> Instant {
        let now = Instant::now();
        while self.next + self.period <= now {
            self.next += self.period;
        }
        thread::sleep(self.next.saturating_duration_since(now));
        let due = self.next;
        self.next += self.period;
        due
    }
}

/// Asks for the scheduling that audio threads use. macOS otherwise wakes
/// threads up to 5 ms late to save power. On failure we just run less evenly.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // libc would rather we added another crate for the timebase.
pub fn make_thread_realtime(period: Duration) {
    use libc::{
        THREAD_TIME_CONSTRAINT_POLICY, THREAD_TIME_CONSTRAINT_POLICY_COUNT, mach_timebase_info,
        pthread_mach_thread_np, pthread_self, thread_policy_set, thread_time_constraint_policy,
    };

    // SAFETY: plain system calls about the current thread, given pointers to
    // locals of the types they expect.
    let result = unsafe {
        let mut base = mach_timebase_info { numer: 0, denom: 0 };
        mach_timebase_info(&mut base);
        let ticks =
            |d: Duration| (d.as_nanos() * base.denom as u128 / base.numer.max(1) as u128) as u32;
        let mut policy = thread_time_constraint_policy {
            period: ticks(period),
            computation: ticks(period / 5),
            constraint: ticks(period / 2),
            preemptible: 1,
        };
        thread_policy_set(
            pthread_mach_thread_np(pthread_self()),
            THREAD_TIME_CONSTRAINT_POLICY as _,
            (&raw mut policy).cast(),
            THREAD_TIME_CONSTRAINT_POLICY_COUNT,
        )
    };
    if result != 0 {
        eprintln!("Could not get real-time priority; output may be less even.");
    }
}

#[cfg(not(target_os = "macos"))]
pub fn make_thread_realtime(_: Duration) {}

/// Stops macOS from slowing us down when our window is hidden, or going to
/// sleep in the middle of a show. Lasts until the program ends.
#[cfg(target_os = "macos")]
pub fn keep_awake() {
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, ns_string};

    let options = NSActivityOptions::UserInitiated | NSActivityOptions::LatencyCritical;
    let activity = NSProcessInfo::processInfo()
        .beginActivityWithOptions_reason(options, ns_string!("Sending light levels"));
    // The activity ends when this is released, so never do.
    std::mem::forget(activity);
}

#[cfg(not(target_os = "macos"))]
pub fn keep_awake() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_missed_ticks_and_keeps_phase() {
        let period = Duration::from_millis(20);
        let start = Instant::now();
        let mut ticker = Ticker::new(start, period);
        ticker.wait();
        thread::sleep(period * 5 / 2);
        // 50 ms or more have passed, so the tick at 40 ms is due and the one
        // at 20 ms is forgotten. A busy machine may have us skip further.
        ticker.wait();
        let next = ticker.next - start;
        assert!(next >= period * 3, "{next:?}");
        assert_eq!(next.as_nanos() % period.as_nanos(), 0);
        ticker.wait();
        assert!(start.elapsed() >= next);
    }
}
