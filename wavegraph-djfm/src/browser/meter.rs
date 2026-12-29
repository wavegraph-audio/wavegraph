//! USB storage observations for the diagnostic build. Only CPU0 touches
//! this module. One timing record lives inside one physical drive.read.
//! The fixed-size report is the only state shared with the display.

use fm1::time::Timers;

const US: u32 = Timers::CRYSTAL_HZ / 1_000_000;
const MS: u32 = Timers::CRYSTAL_HZ / 1_000;

#[derive(Default)]
pub(super) struct Read {
    begin: Option<u32>,
    end: u32,
    gap: u32,
}

impl Read {
    // Time around the entire coalesced poll. Sampling each status register
    // poll instead would perturb the packet turnaround we want to measure.
    pub(super) fn enter(&mut self, ticks: u32) {
        if self.begin.is_some() {
            self.gap = self.gap.saturating_add(ticks.wrapping_sub(self.end));
        } else {
            self.begin = Some(ticks);
        }
    }

    pub(super) fn leave(&mut self, ticks: u32) {
        self.end = ticks;
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Report {
    pub elapsed: u16,
    pub sectors: u16,
    pub calls: u16,
    pub singles: u16,
    pub wall: u16,
    pub gap: u16,
    pub peak: u16,
    pub adjacent_us: u16,
    pub jump_us: u16,
    pub jumps: u16,
    pub singles_only: bool,
    #[cfg(feature = "usb-queue")]
    pub pairs: u16,
    #[cfg(feature = "usb-queue")]
    pub hits: u16,
    #[cfg(feature = "usb-queue")]
    pub max_gap_us: u16,
    #[cfg(feature = "usb-irq")]
    pub irq: u16,
    #[cfg(feature = "usb-irq")]
    pub assist: u16,
}

fn cap(n: u32) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

#[derive(Default)]
struct Bin {
    ticks: u32,
    n: u16,
}

impl Bin {
    fn mean_us(&self) -> u16 {
        cap((self.ticks / US)
            .checked_div(u32::from(self.n))
            .unwrap_or(0))
    }
}

#[derive(Default)]
pub(super) struct Meter {
    start: u64,
    next: Option<u32>,
    report: Report,
    ticks: u32,
    gaps: u32,
    adjacent: Bin,
    jump: Bin,
}

impl Meter {
    pub(super) fn new(start: u64) -> Self {
        Self {
            start,
            ..Self::default()
        }
    }

    #[cfg(feature = "usb-queue")]
    pub fn hit(&mut self) {
        self.report.hits = self.report.hits.saturating_add(1);
    }
    #[cfg(feature = "usb-queue")]
    pub fn pair(&mut self, gap: Option<u32>) {
        if let Some(ticks) = gap {
            self.report.pairs = self.report.pairs.saturating_add(1);
            self.report.max_gap_us = self.report.max_gap_us.max(cap(ticks.div_ceil(US)));
        }
    }

    // Only successful calls reach this method. A failure retires the
    // connection and the complete accumulation, including the last LBA.
    pub(super) fn complete(&mut self, now: u64, lba: u32, n: u16, read: &Read) -> Option<Report> {
        let elapsed = now.saturating_sub(self.start);
        let ticks = read.end.wrapping_sub(read.begin?);
        let last = self.next;
        self.next = lba.checked_add(u32::from(n));
        let r = &mut self.report;
        r.calls = r.calls.saturating_add(1);
        r.sectors = r.sectors.saturating_add(n);
        r.singles = r.singles.saturating_add(u16::from(n == 1));
        r.peak = r.peak.max(cap(ticks.div_ceil(MS)));
        self.ticks = self.ticks.saturating_add(ticks);
        self.gaps = self.gaps.saturating_add(read.gap);
        if usize::from(n) == super::READ_SECTORS
            && let Some(next) = last
        {
            let bin = if lba == next {
                &mut self.adjacent
            } else {
                &mut self.jump
            };
            bin.n = bin.n.saturating_add(1);
            bin.ticks = bin.ticks.saturating_add(ticks);
        }
        if elapsed < 1000 {
            return None;
        }
        r.elapsed = u16::try_from(elapsed).unwrap_or(u16::MAX);
        r.wall = cap(self.ticks / MS);
        r.gap = cap(self.gaps / MS);
        r.adjacent_us = self.adjacent.mean_us();
        r.jump_us = self.jump.mean_us();
        r.jumps = self.jump.n;
        let out = *r;
        let next = self.next;
        *self = Self::new(now);
        self.next = next;
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipped_reads_affect_totals_but_stay_out_of_full_run_means() {
        let mut meter = Meter::new(0);
        let n = u16::try_from(super::super::READ_SECTORS).expect("small run");
        let mut short = Read::default();
        short.enter(0);
        short.leave(MS);
        let mut full = Read::default();
        full.enter(0);
        full.leave(6 * MS);
        assert_eq!(meter.complete(10, 0, 1, &short), None);
        assert_eq!(meter.complete(20, 127, n / 2, &short), None);
        let report = meter
            .complete(1000, 127 + u32::from(n / 2), n, &full)
            .expect("first window");
        assert_eq!((report.calls, report.singles, report.wall), (3, 1, 8));
        assert_eq!(
            (report.adjacent_us, report.jump_us, report.jumps),
            (6000, 0, 0)
        );
    }

    #[test]
    fn gaps_belong_to_their_read_across_wrap_and_bucket_edges() {
        let n = u16::try_from(super::super::READ_SECTORS).expect("small run");
        let step = u32::from(n);
        let mut meter = Meter::new(100);
        let mut slow = Read::default();
        let t = u32::MAX - MS;
        slow.enter(t);
        slow.leave(t.wrapping_add(MS));
        slow.enter(t.wrapping_add(4 * MS));
        slow.leave(t.wrapping_add(5 * MS));
        let mut fast = Read::default();
        fast.enter(100);
        fast.leave(100 + 2 * MS);
        assert_eq!(meter.complete(150, 0, 1, &fast), None);
        assert_eq!(meter.complete(300, 1, n, &fast), None);
        assert_eq!(meter.complete(900, 200, n, &slow), None);
        let first = meter
            .complete(1100, 200 + step, n, &slow)
            .expect("first full window");
        assert_eq!(
            first,
            Report {
                elapsed: 1000,
                sectors: 1 + 3 * n,
                calls: 4,
                singles: 1,
                wall: 14,
                gap: 6,
                peak: 5,
                adjacent_us: 3500,
                jump_us: 5000,
                jumps: 1,
                singles_only: false,
                #[cfg(feature = "usb-irq")]
                irq: 0,
                #[cfg(feature = "usb-irq")]
                assist: 0,
                #[cfg(feature = "usb-queue")]
                pairs: 0,
                #[cfg(feature = "usb-queue")]
                hits: 0,
                #[cfg(feature = "usb-queue")]
                max_gap_us: 0,
            }
        );
        let next = meter
            .complete(2107, 200 + 2 * step, n, &fast)
            .expect("next full window");
        assert_eq!(
            (next.elapsed, next.adjacent_us, next.jump_us, next.gap),
            (1007, 2000, 0, 0)
        );
        // First packet on a different physical connection has no predecessor.
        let fresh = Meter::new(0)
            .complete(1000, 200 + 3 * step, n, &fast)
            .expect("new session");
        assert_eq!((fresh.jumps, fresh.adjacent_us, fresh.wall), (0, 0, 2));
    }
}

#[test]
#[cfg(feature = "usb-queue")]
fn queued_single_use_hits_are_separate_from_physical_requests() {
    let mut m = Meter::new(0);
    let mut t = Read::default();
    t.enter(100);
    t.leave(100 + 9 * MS);
    m.pair(Some(3 * US + 1));
    m.hit();
    let r = m.complete(1000, 10, 16, &t).expect("meter window");
    assert_eq!(
        (r.calls, r.sectors, r.wall, r.pairs, r.hits, r.max_gap_us),
        (1, 16, 9, 1, 1, 4)
    );
    assert_eq!(m.report.pairs, 0);
}
