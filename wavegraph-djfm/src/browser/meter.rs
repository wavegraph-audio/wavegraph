//! USB storage observations for HOME. Only CPU0 touches this module.
//! One timing record spans one physical read or queued pair.
//! The fixed-size report is the only state shared with the display.

use fm1::time::Timers;

const US: u32 = Timers::CRYSTAL_HZ / 1_000_000;
const MS: u32 = Timers::CRYSTAL_HZ / 1_000;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Report {
    pub elapsed: u16,
    pub sectors: u16,
    pub calls: u16,
    pub singles: u16,
    pub wall: u16,
    pub singles_only: bool,
    pub pairs: u16,
    pub hits: u16,
    pub max_gap_us: u16,
    pub assist: u16,
}

fn cap(n: u32) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

pub(super) struct Meter {
    start: u64,
    report: Report,
    ticks: u32,
}

impl Meter {
    pub(super) fn new(start: u64) -> Self {
        Self {
            start,
            report: Report::default(),
            ticks: 0,
        }
    }

    pub fn hit(&mut self) {
        self.report.hits = self.report.hits.saturating_add(1);
    }

    pub fn pair(&mut self, gap: Option<u32>) {
        if let Some(ticks) = gap {
            self.report.pairs = self.report.pairs.saturating_add(1);
            self.report.max_gap_us = self.report.max_gap_us.max(cap(ticks.div_ceil(US)));
        }
    }

    // Sample the clock only at the edges of the physical transfer. Its
    // 1200 ms deadline is shorter than one wrap of the 24 MHz counter,
    // so wrapping subtraction includes the time between executor polls.
    pub(super) fn complete(&mut self, now: u64, n: u16, begin: u32, end: u32) -> Option<Report> {
        let elapsed = now.saturating_sub(self.start);
        let r = &mut self.report;
        r.calls = r.calls.saturating_add(1);
        r.sectors = r.sectors.saturating_add(n);
        r.singles = r.singles.saturating_add(u16::from(n == 1));
        self.ticks = self.ticks.saturating_add(end.wrapping_sub(begin));
        if elapsed < 1000 {
            return None;
        }
        r.elapsed = u16::try_from(elapsed).unwrap_or(u16::MAX);
        r.wall = cap(self.ticks / MS);
        let out = *r;
        *self = Self::new(now);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipped_and_full_reads_share_a_window_across_timer_wrap() {
        let mut meter = Meter::new(100);
        let start = u32::MAX - MS;
        assert_eq!(meter.complete(200, 1, 0, MS), None);
        assert_eq!(meter.complete(900, 4, 0, MS), None);
        let first = meter
            .complete(1100, 8, start, start.wrapping_add(6 * MS))
            .expect("first full window");
        assert_eq!(
            first,
            Report {
                elapsed: 1000,
                sectors: 13,
                calls: 3,
                singles: 1,
                wall: 8,
                ..Report::default()
            }
        );
        let next = meter
            .complete(2107, 8, 10, 10 + 2 * MS)
            .expect("next window");
        assert_eq!(
            (next.elapsed, next.calls, next.singles, next.wall),
            (1007, 1, 0, 2)
        );
    }

    #[test]
    fn queued_single_use_hits_are_separate_from_physical_requests() {
        let mut m = Meter::new(0);
        m.pair(Some(3 * US + 1));
        m.hit();
        let r = m
            .complete(1000, 16, 100, 100 + 9 * MS)
            .expect("meter window");
        assert_eq!(
            (r.calls, r.sectors, r.wall, r.pairs, r.hits, r.max_gap_us),
            (1, 16, 9, 1, 1, 4)
        );
        assert_eq!(m.report, Report::default());
    }
}
