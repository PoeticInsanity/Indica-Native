//! Streamline counts the engine's picture too. Some cards always return one.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Report {
    pub requested: u32,
    /// Pictures and matching base presents in the last second, if informative.
    pub sdk: Option<(u32, u32)>,
}

impl Report {
    pub(crate) fn summary(self) -> String {
        match self.sdk {
            Some((fps, _)) => format!("{}  {fps} FPS", self.multiplier()),
            None => "N/A".into(),
        }
    }

    pub(crate) fn multiplier(self) -> String {
        match self.sdk {
            Some((pictures, base)) => format!("{:.1}x", pictures as f64 / base as f64),
            None => "N/A".into(),
        }
    }
}

pub(super) struct Counter {
    requested: u32,
    recent: VecDeque<(Instant, u32)>,
    interval: [u64; 2],
}

impl Counter {
    pub(super) const fn new() -> Self {
        Self {
            requested: 0,
            recent: VecDeque::new(),
            interval: [0; 2],
        }
    }

    pub(super) fn request(&mut self, extra: u32) {
        if self.requested != extra {
            self.invalidate();
            self.requested = extra;
        }
    }

    fn expire(&mut self, now: Instant) {
        while self
            .recent
            .front()
            .is_some_and(|&(at, _)| now.saturating_duration_since(at) >= Duration::from_secs(1))
        {
            self.recent.pop_front();
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.recent.clear();
    }

    pub(super) fn record(&mut self, now: Instant, count: u32) {
        self.expire(now);
        self.interval[0] += u64::from(count);
        self.interval[1] += 1;
        self.recent.push_back((now, count));
    }

    pub(super) fn report(&mut self, now: Instant) -> Option<Report> {
        if self.requested == 0 {
            return None;
        }
        self.expire(now);
        let base = self.recent.len() as u32;
        let pictures = self.recent.iter().try_fold(0u32, |sum, &(_, n)| {
            if n == 0 {
                return None;
            }
            sum.checked_add(n)
        });
        let sdk = pictures.filter(|&n| n > base).map(|n| (n, base));
        Some(Report {
            requested: self.requested + 1,
            sdk,
        })
    }

    pub(super) fn take_interval(&mut self) -> [u64; 2] {
        std::mem::take(&mut self.interval)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdk_counts_are_independent_of_the_request() {
        let now = Instant::now();
        let mut counter = Counter::new();
        counter.request(2);
        counter.record(now, 2);
        let report = counter.report(now).unwrap();
        assert_eq!(report.requested, 3);
        assert_eq!(report.multiplier(), "2.0x");
        counter.request(2);
        counter.record(now, 3);
        assert_eq!(counter.report(now).unwrap().sdk, Some((5, 2)));
        assert_eq!(counter.take_interval(), [5, 2]);
        assert_eq!(counter.take_interval(), [0, 0]);
        assert_eq!(counter.report(now).unwrap().multiplier(), "2.5x");
        assert_eq!(
            counter.report(now + Duration::from_secs(1)).unwrap().sdk,
            None
        );
    }

    #[test]
    fn missing_counts_and_a_constant_one_are_unknown() {
        let now = Instant::now();
        for count in [1, 0] {
            let mut counter = Counter::new();
            counter.request(3);
            for _ in 0..5 {
                counter.record(now, count);
            }
            assert_eq!(counter.report(now).unwrap().multiplier(), "N/A");
        }
    }

    #[test]
    fn switching_off_or_resizing_starts_a_fresh_sample() {
        let now = Instant::now();
        let mut counter = Counter::new();
        assert_eq!(counter.report(now), None);
        for extra in 1..=3 {
            counter.request(extra);
            assert_eq!(counter.report(now).unwrap().sdk, None);
            counter.record(now, extra + 1);
            assert_eq!(counter.report(now).unwrap().sdk, Some((extra + 1, 1)));
        }
        counter.invalidate();
        assert_eq!(counter.report(now).unwrap().sdk, None);
        counter.record(now, 2);
        // Both resize and switching off stop the current request.
        counter.request(0);
        assert_eq!(counter.report(now), None);
        counter.request(3);
        assert_eq!(counter.report(now).unwrap().sdk, None);
    }
}
