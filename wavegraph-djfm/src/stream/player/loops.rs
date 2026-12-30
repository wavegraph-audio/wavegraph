//! Repeat a source interval without issuing a deck seek at each boundary.
//! Small loops fit in the existing PCM ring. For longer loops the reader
//! queues the head immediately after the tail, so interpolation and key
//! lock see consecutive input even when the displayed position wraps.

use super::{Backfill, CAPACITY, LIVE_COLUMNS, LIVE_FRAMES, Queue, Reader, access};
use crate::controls::BeatLoop;
use wavegraph_vocoder::MARGIN;

// A queued head spans at most one ring of PCM, plus an unaligned bin.
pub(super) const PEAKS: usize = CAPACITY.div_ceil(LIVE_FRAMES as usize) + 1;

#[derive(Clone, Copy)]
pub(super) enum Repeat {
    Off,
    Cached(BeatLoop),
    Spliced(BeatLoop),
}

impl BeatLoop {
    fn frames(self) -> u32 {
        self.end.get() - self.start
    }
}

impl Repeat {
    pub(super) fn cached(self) -> bool {
        matches!(self, Self::Cached(_))
    }

    pub(super) fn spliced_frames(self) -> u32 {
        match self {
            Self::Spliced(span) => span.frames(),
            _ => 0,
        }
    }
}

impl Queue {
    // Distant loop heads can alias still visible live peaks. Keep their
    // colors separately until the exact DAC block that crosses the join.
    pub(super) fn forward_peak(&mut self, pos: u32, x: usize, column: u8) {
        if let Repeat::Spliced(span) = self.repeat
            && self.trace.decoded(span.start / LIVE_FRAMES).is_none()
        {
            let bin = pos / LIVE_FRAMES - span.start / LIVE_FRAMES;
            let cell = &mut self.loop_peaks[usize::try_from(bin).expect("queued column")];
            if crate::stream::prefer_peak(*cell, column) {
                *cell = column;
            }
        } else {
            self.trace.record(pos, x, column);
        }
    }

    fn reveal_head(&mut self, span: BeatLoop) {
        let first = span.start / LIVE_FRAMES;
        if self.trace.decoded(first).is_none() {
            let end = self.producer();
            self.trace.first_bin = first;
            self.trace.end = end.div_ceil(64);
            let bins = usize::try_from(end.div_ceil(LIVE_FRAMES) - first).expect("queued bins");
            for (n, &peak) in self.loop_peaks[..bins].iter().enumerate() {
                self.trace.columns[(usize::try_from(first).expect("column") + n) % LIVE_COLUMNS] =
                    peak;
            }
            self.trace.revision = self.trace.revision.wrapping_add(1);
        }
    }

    // A lap's tail is valid filter history but never scratch or cue
    // history. A streamed tail lasts only until a writer reuses it.
    pub(super) fn guard_history(&self) -> usize {
        if self.loop_guard == 0 {
            self.history
        } else if self.repeat.cached() {
            self.history.max(MARGIN)
        } else {
            self.history.max(MARGIN.min(CAPACITY - self.len))
        }
    }

    pub(super) fn available(&self) -> usize {
        if self.repeat.cached() {
            CAPACITY
        } else {
            self.len
        }
    }

    // A search can only address the linear part of the queue. Samples
    // after a splice are earlier in the file, not new forward territory.
    pub(super) fn linear_end(&self) -> u32 {
        match self.repeat {
            Repeat::Spliced(span) => span.end.get(),
            _ => self.producer(),
        }
    }

    fn copy_arc(&self, first: usize, dst: &mut [[i16; 2]]) {
        let n = dst.len().min(CAPACITY - first);
        let (a, b) = dst.split_at_mut(n);
        a.copy_from_slice(&self.pcm[first..first + n]);
        b.copy_from_slice(&self.pcm[..b.len()]);
    }

    // Use identical samples for FIR guards and the longer vocoder window.
    // Only a resident loop needs a virtual wrap. A streamed join is
    // already in playback order, including across the physical ring end.
    pub(super) fn copy_pcm(&self, back: usize, mut dst: &mut [[i16; 2]]) {
        let first = (self.first + CAPACITY - back) % CAPACITY;
        let Repeat::Cached(span) = self.repeat else {
            return self.copy_arc(first, dst);
        };
        let length = usize::try_from(span.frames()).expect("resident interval");
        let mut until =
            usize::try_from(span.end.get() - self.consumed).expect("resident tail") + back;
        let head = (first + until + CAPACITY - length) % CAPACITY;
        let mut first = first;
        if self.loop_guard != 0 && until > length {
            // The filter reaches across the preceding wrap. Its left
            // margin is shorter than the shortest supported interval.
            until -= length;
            first = (first + length) % CAPACITY;
        }
        let n = until.min(dst.len());
        self.copy_arc(first, &mut dst[..n]);
        dst = &mut dst[n..];
        while !dst.is_empty() {
            let n = length.min(dst.len());
            self.copy_arc(head, &mut dst[..n]);
            dst = &mut dst[n..];
        }
    }

    pub(super) fn advance_block(&mut self, back: usize, used: usize, mut limit: usize) {
        let delta =
            i32::try_from(used).expect("one block") - i32::try_from(back).expect("one block");
        let mut frame = self.consumed.saturating_add_signed(delta);
        let mut rewind = 0;
        self.loop_guard = self
            .loop_guard
            .saturating_sub(u16::try_from(used).expect("one block"));
        if let Repeat::Cached(span) | Repeat::Spliced(span) = self.repeat {
            let cached = self.repeat.cached();
            if cached {
                limit = CAPACITY;
            }
            // The shortest pad at 999.99 BPM and 44.1 kHz still spans
            // 331 frames. A DAC block advances at most 2 * 128 frames.
            if frame >= span.end.get() {
                frame -= span.frames();
                self.loop_guard = u16::try_from(
                    MARGIN.saturating_sub(usize::try_from(frame - span.start).expect("one block")),
                )
                .expect("filter margin");
                // Keep the vocoder's clock monotonic across source wraps.
                self.repeated = self.repeated.wrapping_add(span.frames());
                if cached {
                    rewind = usize::try_from(span.frames()).expect("resident interval");
                } else {
                    // The previous tail is not valid scratch history at
                    // the new position. Keep only the played head prefix.
                    limit = usize::try_from(frame - span.start).expect("one block");
                    self.reveal_head(span);
                    self.repeat = Repeat::Off;
                }
            }
        }
        self.first = (self.first + 2 * CAPACITY + used - back - rewind) % CAPACITY;
        self.history = (self.history - back + used - rewind).min(limit);
        self.len = self.len + back + rewind - used;
        self.position(frame);
    }

    // Change the physical layout only between decoder packets. Return
    // the old decoder end and the exact source frame needed at the join.
    pub(super) fn plan_loop(&mut self, wanted: Option<BeatLoop>) -> Option<(u32, u32)> {
        match self.repeat {
            Repeat::Cached(old) if Some(old) == wanted => return None,
            Repeat::Cached(_) => {
                self.loop_guard = 0;
                self.repeat = Repeat::Off;
            }
            Repeat::Spliced(old) => {
                if Some(old) == wanted {
                    return None;
                }
                // Cancel only the speculative head. The original tail
                // remains audible while the reader restores the exit.
                let end = self.decoder_end();
                self.len = usize::try_from(old.end.get() - self.consumed).expect("queued tail");
                self.repeat = Repeat::Off;
                self.backfill = None;
                self.eof = false;
                return Some((end, old.end.get()));
            }
            Repeat::Off => {}
        }
        let span = wanted?;
        let end = self.producer();
        if self.backfill.is_some() || self.consumed >= span.end.get() || end < span.end.get() {
            return None;
        }
        if self.oldest() <= span.start {
            self.repeat = Repeat::Cached(span);
            return None;
        }
        self.len = usize::try_from(span.end.get() - self.consumed).expect("queued tail");
        self.repeat = Repeat::Spliced(span);
        self.loop_peaks.fill(0);
        self.eof = false;
        Some((end, span.start))
    }
}

impl Reader<'_> {
    pub(super) fn prepare_loop(&mut self, wanted: Option<BeatLoop>) -> bool {
        let restart = access(self.pipe, |q| q.plan_loop(wanted));
        if let Some((end, first)) = restart {
            // Cursor lookup and codec reset stay outside the DAC lock.
            // An empty reverse interval makes feed skip decoder warmup
            // up to the new producer, without writing scratch history.
            let next = self.restart_loop(end, first);
            access(self.pipe, |q| {
                q.backfill = Some(Backfill {
                    next,
                    first,
                    edge: 0,
                });
            });
        }
        // Keep at most one pending join. After the DAC crosses it the
        // ring is linear again and the next turn can plan another lap.
        access(self.pipe, |q| {
            if matches!(q.repeat, Repeat::Spliced(s) if q.producer() >= s.end.get()) {
                q.refilling = false;
                return false;
            }
            true
        })
    }
}
