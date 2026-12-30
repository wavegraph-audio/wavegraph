//! Decode one AAC, MP3, native FLAC, or PCM block per USB turn.
//! The two cursors, bit reservoirs, and synthesis histories are independent.
//! The packet and stereo output planes are shared by alternating turns.

use super::{
    Format, GUARD, HALF_WINDOW, LIVE_COLUMNS, LIVE_FRAMES, OUTPUT_FRAMES, State, Trace, Window,
    estimate::Estimate,
};
use crate::audio::Platter;
use crate::browser::analysis::Detail;
use crate::controls::{Controls, Settings};
use core::cell::RefCell;
use critical_section::Mutex;
use fm1_fat32::{BlockDevice, Error, File, Volume};
use wavegraph_mp3::{Mp3FrameDecoder, Mp3FrameInfo};

mod aac;
mod flac;
#[cfg(test)]
mod jog_tests;
#[cfg(test)]
mod lock_tests;
mod loops;
mod pcm;
#[cfg(test)]
pub(crate) mod pcm_tests;
mod seek;
#[cfg(test)]
mod seek_tests;

const FRAME: usize = 1152;
const BLOCK: usize = 4608;
// Stereo PCM16 at four bytes per frame uses 90 KiB for both decks.
// Signed Q16 must cover the entire occupied arc without overflowing.
const CAPACITY: usize = 11_520;
const _: () = assert!(CAPACITY < 1 << 15);
// At 48 kHz, retain 40 ms of history and leave 9,600 frames (200 ms)
// ahead of the head for two maximum-size FLAC packets and a DAC refill.
const HISTORY: usize = 1920;
// Three MPEG frames give 72 ms at 48 kHz, or about 78 ms at 44.1 kHz.
// Use the same lead after starvation as when first enabling PLAY.
const PREROLL: usize = 3 * FRAME;
const _: () = assert!(PREROLL + BLOCK + HISTORY <= CAPACITY);
const _: () = assert!(OUTPUT_FRAMES == 128);
const _: () = assert!((CAPACITY + 2 * 48_000).div_ceil(LIVE_FRAMES as usize) < LIVE_COLUMNS);
// FLAC, WAV, and AIFF output left-aligned integers. AAC and MP3 borrow
// that storage as floats for one decode and conversion.
type Planes = [[i32; BLOCK]; 2];
type Pipe = Mutex<RefCell<Queue>>;

/// Measure how much wall time this reader spends supplying a second of
/// source audio. Count USB waits, preemption, decoding, and analysis.
/// Time spent servicing another deck between turns never enters the sum.
#[derive(Default)]
struct Supply {
    ticks: [u32; 2],
    frames: u32,
    ms: [u16; 2],
}

impl Supply {
    const EMPTY: Self = Self {
        ticks: [0; 2],
        frames: 0,
        ms: [0; 2],
    };

    fn primed(&self) -> bool {
        self.frames >= u32::try_from(PREROLL).expect("small preroll")
    }

    fn record(&mut self, elapsed: u32, waiting: u32, frames: usize, rate48: bool) {
        let rate = if rate48 { 48_000 } else { 44_100 };
        self.ticks[0] = self.ticks[0].saturating_add(elapsed);
        self.ticks[1] = self.ticks[1].saturating_add(elapsed.saturating_sub(waiting));
        self.frames += u32::try_from(frames).expect("one packet");
        // Show the cost of the first preroll even if the next read
        // stalls. Keep those packets in the first full-second average.
        if self.frames >= rate || (self.primed() && self.ms[0] == 0) {
            // Normalize elapsed ms by the actual source duration. Even
            // 60,000 ms * 48,000 Hz fits u32. A short initial interval
            // can still exceed the display range after normalization.
            self.ms = self.ticks.map(|ticks| {
                let duration = ticks / (fm1::time::Timers::CRYSTAL_HZ / 1000);
                u16::try_from(duration.min(60_000) * rate / self.frames).unwrap_or(u16::MAX)
            });
        }
        if self.frames >= rate {
            self.frames = 0;
            self.ticks = [0; 2];
        }
    }
}

// Unshifted jog reports are intermittent. Keep requesting earlier PCM
// across short gaps, without turning a scratch into a transport seek.
// The zero initializer keeps both large rings in BSS.
#[derive(Clone, Copy)]
struct Backspin {
    blocks: u8,
    held: bool,
    // Q16 distance at the rear seam, bounded to one normal top tick.
    missing: i32,
}

impl Backspin {
    const IDLE: Self = Self {
        blocks: 0,
        held: false,
        missing: 0,
    };

    fn active(self, d: &Settings) -> bool {
        self.blocks != 0 && self.held == d.hold && (d.hold || !d.playing) && d.scrub == 0
    }

    fn update(&mut self, d: &Settings, start: i32, finish: i32) -> (i32, i32) {
        // A new gesture or a reversal cancels any unplayed displacement.
        // Twelve DAC blocks cover the same 35 ms gap as Platter::motion.
        if !self.active(d) || finish > 0 {
            *self = Self::IDLE;
        }
        if d.scrub == 0 && (d.hold || !d.playing) && finish < 0 {
            self.held = d.hold;
            self.blocks = 12;
        } else {
            self.blocks = self.blocks.saturating_sub(1);
        }

        // After a delayed read, finish a short stroke before resting.
        // A ramp moves 64 * (start + finish) Q16 units, so each end can
        // contribute at most 64 * 2 frames. Never exceed the DAC window.
        if self.blocks != 0 && self.missing != 0 && start == 0 && finish == 0 {
            let sum = (self.missing >> 6).min(4 << 16);
            self.missing -= sum << 6;
            return (-(sum / 2), -(sum - sum / 2));
        }
        (start, finish)
    }
}

// Split the ring between forward audio, history, and an earlier interval
// decoded in the file's natural direction. Native FLAC can borrow a little
// more from the forward tail to keep a full packet behind the needle.
const BACK: usize = (CAPACITY - BLOCK) / 2;
const _: () = assert!(BACK >= HISTORY);
const _: () = assert!(CAPACITY - 2 * BLOCK >= 2 * FRAME);

#[derive(Clone, Copy)]
struct Backfill {
    next: u32,
    first: u32,
    edge: u32,
}

/// Report the actual decoder after its first successful packet. A
/// filename or its library entry can disagree with the file contents.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Decoder {
    Idle = 0,
    Flac = b'F',
    Pcm = b'P',
    Mp3 = b'M',
    Aac = b'A',
}

struct Queue {
    decoder: Decoder,
    pcm: [[i16; 2]; CAPACITY],
    first: usize,
    len: usize,
    history: usize,
    backspin: Backspin,
    backfill: Option<Backfill>,
    repeat: loops::Repeat,
    repeated: u32,
    loop_guard: u16,
    loop_peaks: [u8; loops::PEAKS],
    phase: i32,
    platter: Platter,
    wheel: i32,
    consumed: u32,
    trace: Trace,
    supply: Supply,
    refilling: bool,
    eof: bool,
}

impl Queue {
    const fn new() -> Self {
        Self {
            decoder: Decoder::Idle,
            pcm: [[0; 2]; CAPACITY],
            first: 0,
            len: 0,
            history: 0,
            backspin: Backspin::IDLE,
            backfill: None,
            repeat: loops::Repeat::Off,
            repeated: 0,
            loop_guard: 0,
            loop_peaks: [0; loops::PEAKS],
            phase: 0,
            platter: Platter::new(),
            wheel: 0,
            consumed: 0,
            trace: Trace::EMPTY,
            supply: Supply::EMPTY,
            refilling: false,
            eof: false,
        }
    }

    fn reset(&mut self) {
        self.rewind();
        self.trace.generation = self.trace.generation.wrapping_add(1);
        self.trace.overview.fill(0);
        self.trace.frames = 0;
        self.trace.rate48 = false;
        self.trace.bpm = 0;
        self.trace.key = None;
    }

    fn rewind(&mut self) {
        self.trace.end = 0;
        self.trace.columns.fill(0);
        self.trace.detail.first = 0;
        self.trace.detail.end = 0;
        self.trace.detail.total = 0;
        self.trace.detail.rgb = false;
        self.restart_at(0);
    }

    fn restart_at(&mut self, frame: u32) {
        // Export rows use absolute track positions. A same-track search
        // can keep them even if the decoder needs a new PCM window.
        // Live peaks describe one continuous interval, so retain them
        // only when decoding resumes inside it or at its upper edge.
        let adjacent = frame.div_ceil(64) == self.trace.end;
        if !adjacent && self.trace.decoded(frame / LIVE_FRAMES).is_none() {
            self.trace.end = 0;
        }
        // The empty queue makes every old PCM sample unreachable.
        self.first = 0;
        self.len = 0;
        self.history = 0;
        self.backspin = Backspin::IDLE;
        self.backfill = None;
        self.repeat = loops::Repeat::Off;
        self.repeated = 0;
        self.loop_guard = 0;
        self.phase = 0;
        self.platter = Platter::new();
        self.wheel = 0;
        self.position(frame);
        self.supply = Supply::EMPTY;
        self.decoder = Decoder::Idle;
        self.trace.progress = 0;
        self.refilling = false;
        self.eof = false;
    }

    // During a long MP3 search the reader walks real packet boundaries
    // for VBR accuracy. Keep two seconds of live history, one extra bin
    // for display rounding, and one full packet to warm both filters.
    // The packet being considered also has to fit before that interval.
    fn scan_mp3(&self, target: u32) -> bool {
        let past = 2 * self.trace.rate() + LIVE_FRAMES;
        let packets = u32::try_from(2 * FRAME).expect("two packets");
        matches!(self.decoder, Decoder::Mp3)
            && self.backfill.is_none()
            && self.len == 0
            && target.saturating_sub(self.consumed) >= past + packets
    }

    // Only complete, discarded MP3 packets can skip synthesis. Keep a
    // full two-granule packet before the first useful frame, including
    // when the requested history begins partway through a packet.
    fn prime_mp3(&self) -> bool {
        let two_packets = u32::try_from(2 * FRAME).expect("two packets");
        matches!(self.decoder, Decoder::Mp3)
            && self
                .backfill
                .is_some_and(|fill| fill.first.saturating_sub(fill.next) >= two_packets)
    }

    // A reverse fill owns a separate cursor. During a forward scan
    // the motor is stopped and the queue is empty. A skipped packet
    // breaks continuity with both the PCM history and the live peaks.
    fn advance_preroll(&mut self) -> u32 {
        let packet = u32::try_from(FRAME).expect("one packet");
        if let Some(fill) = &mut self.backfill {
            fill.next += packet;
            fill.next
        } else {
            debug_assert_eq!(self.len, 0);
            self.history = 0;
            self.trace.end = 0;
            self.position(self.consumed + packet);
            self.consumed
        }
    }

    fn source_tag(&self) -> [u8; 2] {
        let detail = &self.trace.detail;
        let coverage = if detail.ready() && detail.rgb {
            b'C'
        } else if detail.ready() {
            b'+'
        } else if detail.total == 0 {
            b'-'
        } else {
            b'~'
        };
        [self.decoder as u8, coverage]
    }

    fn free(&self) -> usize {
        CAPACITY - self.history - self.len
    }

    // Keep played samples until a forward read actually needs their
    // cells. Reserve those cells before the USB await because a wheel
    // reversal during the read can convert history to playable audio.
    // The retained arc can then only shrink before the packet lands.
    fn reserve(&mut self, frames: usize) -> bool {
        if self.repeat.cached() {
            // Keep the complete loop and any linear exit already in the ring.
            return self.free() >= frames;
        }
        if self.backfill.is_none() && self.free() < frames {
            let needed = frames - self.free();
            if self.history.saturating_sub(HISTORY) < needed {
                return false;
            }
            self.history -= needed;
        }
        self.room() >= frames
    }

    fn append(&mut self, chunk: &[[i16; 2]]) {
        debug_assert!(chunk.len() <= self.free());
        let at = (self.first + self.len) % CAPACITY;
        let n = chunk.len().min(CAPACITY - at);
        self.pcm[at..at + n].copy_from_slice(&chunk[..n]);
        self.pcm[..chunk.len() - n].copy_from_slice(&chunk[n..]);
        self.len += chunk.len();
    }

    // Return the initial and final velocities in Q16 source frames per
    // DAC frame. Only the wheel has inertia. Pitch, touch, and the panel
    // scrub keys take effect immediately at each block boundary.
    fn speeds(&mut self, deck: Settings, rate: u32) -> (i32, i32, bool) {
        // Input frames per DAC frame equal rate * 544 / 24000000.
        // Scaling by 65536 gives 65510 at 44.1 kHz or 71303 at 48 kHz.
        // Pitch and rim or panel bend are in tenths of one percent.
        let unity = Settings::unity_step(self.trace.rate48);
        let motor = if deck.scrub != 0 {
            i32::from(deck.scrub.signum()) * (unity * 5 + 2) / 4
        } else if deck.playing && !deck.hold {
            deck.source_step(self.trace.rate48)
        } else {
            0
        };

        // The shared platter clock reports Q32 beats at 128 BPM per
        // 128-frame block. To get Q16 frame velocity, multiply by
        // rate * 60 / (128 * 128 * 2^16) = rate * 15 / 2^28.
        // Limit even a wrapped burst before multiplying, then cap the
        // combined speed to fit the scratch window in either direction.
        let beats = self.platter.motion(deck).clamp(-(1 << 29), 1 << 29);
        let scaled = beats * (15 * i64::from(rate));
        let wheel = i32::try_from((scaled + (1 << 27)) >> 28).expect("bounded velocity");
        let previous = core::mem::replace(&mut self.wheel, wheel);
        let limit = |v: i32| (motor + v).clamp(-(2 << 16), 2 << 16);
        (
            limit(previous),
            limit(wheel),
            deck.scrub != 0 || previous != 0 || wheel != 0,
        )
    }

    // Capture before advancing the cursor. The existing pull still owns
    // every transport decision, including whether this block can play.
    fn pull_job(
        &mut self,
        index: usize,
        deck: Settings,
        out: &mut Window,
        input: &mut crate::key_lock::Input,
    ) {
        if input.wants(index, deck) {
            input.capture(
                |back, dst| self.copy_pcm(back, dst),
                self.guard_history(),
                self.available(),
                self.eof,
                self.consumed.wrapping_add(self.repeated),
                self.phase,
                self.trace.rate48,
            );
        }
        self.pull(deck, out);
    }

    fn pull(&mut self, deck: Settings, out: &mut Window) {
        out.step = 0;
        out.change = 0;
        out.travel = None;
        out.starved = false;
        let rate = self.trace.rate();
        out.frame = u32::try_from(deck.seek).unwrap_or_default();
        if !deck.usb || deck.usb_audio != State::Ready {
            out.seconds = if deck.usb_audio == State::Seeking {
                out.frame / rate
            } else {
                0
            };
            return;
        }
        out.frame = self.consumed;
        out.seconds = self.consumed / rate;
        let (start, finish, scratch) = self.speeds(deck, rate);
        let (start, finish) = self.backspin.update(&deck, start, finish);
        if start == 0 && finish == 0 {
            return;
        }

        // Integrating a linear velocity over 128 frames gives 64 times
        // the sum of its endpoints. Separate positive and negative terms
        // to bound both excursions even if the wheel reverses mid-block.
        // A constant positive velocity needs only its last audible tap.
        let end = self.phase + 64 * (start + finish);
        let left = self.phase + 64 * (start.min(0) + finish.min(0));
        let right = if start == finish {
            self.phase + 127 * start.max(0)
        } else {
            self.phase + 64 * (start.max(0) + finish.max(0))
        };
        let back = usize::try_from(-(left >> 16))
            .expect("nonpositive left tap")
            .min(self.history);
        let ahead = usize::try_from(right >> 16).expect("forward taps") + 2;
        let base = i32::try_from(back).expect("one block") << 16;
        // At a late seam keep only a small remainder. A top tick travels
        // at most 48000 * 1.8 / 248 < 349 source frames. Never replay a
        // long backlog after a stall or attempt to move before frame 0.
        let wheel_back = self.backspin.active(&deck);
        if wheel_back && end + base < 0 && self.oldest() != 0 {
            self.backspin.missing = (self.backspin.missing - (end + base)).min(349 << 16);
        }
        if right == self.phase && base + self.phase == 0 {
            return;
        }
        // Play every complete window already in the ring. Only after a
        // missed window do we require a fresh lead, so slow reads cannot
        // restart playback in brief bursts. Preserve the fractional phase
        // and both clocks. At EOF no further refill is possible.
        let available = self.available();
        if !self.eof
            && right > self.phase
            && (available < ahead || (self.refilling && available < PREROLL))
        {
            // A backspin can leave extra history in a ring that was
            // already awaiting forward preroll. Retire it before we
            // wait, or the next packet may have nowhere to land.
            self.history = self.history.min(HISTORY);
            self.refilling = true;
            out.starved = true;
            return;
        }
        if right > self.phase {
            self.refilling = false;
            if self.len == 0 {
                return;
            }
        }

        // Keep transport coordinates independent of the FIR guards.
        // Extend the copy by up to GUARD frames on each side, using
        // only the occupied arc of this ring. A guard is never a reason
        // to wait for a read or change the position of the playhead.
        let extra = (self.guard_history() - back).min(GUARD);
        let count = extra + back + (ahead + GUARD).min(available);
        let begin = GUARD - extra;
        let stop = begin + count;
        self.copy_pcm(back + extra, &mut out.pcm[begin..stop]);

        // Only the two central taps participate at an incomplete edge.
        // Preserve the old zero extension for their missing right tail.
        let end_of_pairs = GUARD + back + ahead;
        if stop < end_of_pairs {
            out.pcm[stop..end_of_pairs].fill([0; 2]);
        }
        out.valid = [begin, stop];
        out.bank = if self.trace.rate48 {
            super::FractionalDelay::Hz48000
        } else {
            super::FractionalDelay::Hz44100
        };
        out.phase = self.phase + base;
        out.step = start;
        out.change = finish - start;

        // Measure from the oldest trajectory tap, excluding guards. A backward
        // stroke can exchange history for queued frames but never move
        // the producer's absolute offset (consumed + len).
        let end = (end + base).clamp(0, i32::try_from(back + available).expect("ring") << 16);
        if scratch || wheel_back {
            out.travel = Some((end - out.phase, self.trace.rate48));
        }
        let used = usize::try_from(end >> 16).expect("one block");
        self.phase = end & 65535;
        // A complete file has no next packet to reserve space for.
        // Keep the tail for instant cue recall.
        let limit = if (deck.scrub < 0 || wheel_back) && end <= out.phase {
            // A reverse fill can make more than HISTORY frames valid.
            // Keep them until the gesture ends or motion reverses.
            CAPACITY
        } else if self.eof {
            HISTORY.max(PREROLL)
        } else if matches!(self.decoder, Decoder::Flac) && self.backfill.is_none() {
            // A 4096-frame FLAC block can take 93 ms to play. While
            // waiting for that much space, its consumed prefix is still
            // intact. Lend this space to a possible first reverse stroke.
            HISTORY + BLOCK
        } else if matches!(self.decoder, Decoder::Mp3) && self.backfill.is_none() {
            // The next whole MP3 packet can reclaim these cells in
            // reserve(). Until then a backspin can still use them.
            HISTORY + FRAME
        } else {
            HISTORY
        };
        self.advance_block(back, used, limit);
        out.frame = self.consumed;
        out.seconds = self.consumed / rate;
    }

    // The occupied ring ends just before producer(), even across wrap
    // or while a reverse fill is decoding behind it. A paused platter
    // can land on the last sample. A running motor needs a usable lead
    // on release unless the decoder has confirmed the true end of file.
    fn search_last(&self, playing: bool) -> Option<u32> {
        let keep = if playing && !self.eof { PREROLL } else { 1 };
        let tail = self.linear_end();
        let end = match self.trace.frames {
            0 => tail,
            frames => tail.min(frames),
        };
        let last = end.checked_sub(u32::try_from(keep).expect("preroll"))?;
        (last >= self.consumed).then_some(last)
    }
}

fn access<T>(pipe: &Pipe, f: impl FnOnce(&mut Queue) -> T) -> T {
    critical_section::with(|cs| f(&mut pipe.borrow(cs).borrow_mut()))
}

#[cfg(target_os = "none")]
static PIPES: [Pipe; 2] = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];

// Keep the proposed pair together, including a refused LOAD. The live
// IN counters belong to the tracks that actually made it onto the decks.
#[cfg(target_os = "none")]
static LAST_LOAD: Mutex<core::cell::Cell<Option<[u16; 2]>>> =
    Mutex::new(core::cell::Cell::new(None));

#[cfg(target_os = "none")]
pub(crate) fn trace(i: usize) -> Trace {
    access(&PIPES[i], |q| q.trace)
}

/// Snapshot the forward search limit and source clock together.
#[cfg(target_os = "none")]
pub(crate) fn bounds(i: usize, playing: bool) -> (Option<u32>, bool) {
    access(&PIPES[i], |q| (q.search_last(playing), q.trace.rate48))
}

#[cfg(target_os = "none")]
pub(crate) fn pull(i: usize, deck: Settings, out: &mut Window, input: &mut crate::key_lock::Input) {
    access(&PIPES[i], |q| q.pull_job(i, deck, out, input));
}

// Each deck owns one codec slot. MP3 stores its reservoir and synthesis
// histories here. AAC stores overlap history and its container cursors.
// Native FLAC packets are independent (RFC 9639 section 9), so FLAC
// reuses the slot to index a long backspin. Keep the PCM queues intact.
#[allow(
    clippy::large_enum_variant,
    reason = "Each deck owns one static slot. Boxing the FLAC index would require a heap."
)]
enum Workspace {
    Mp3(Mp3FrameDecoder),
    Aac(aac::Stream),
    Flac(seek::Index),
}

// Preserve the original deck budget even when one decoder shrinks.
// The FLAC packet ring needs the entire slot to retain its seek span.
const SLOT_BYTES: usize = if size_of::<usize>() == 4 { 9240 } else { 9264 };
const _: () = assert!(size_of::<Workspace>() <= SLOT_BYTES + 8);

fn decoder() -> Workspace {
    Workspace::Mp3(Mp3FrameDecoder::new())
}

struct Reader<'a> {
    codec: &'a mut Workspace,
    flac: Option<flac::Stream>,
    raw: Option<pcm::Stream>,
    pipe: &'a Pipe,
    start: Option<File>,
    cursor: Option<File>,
    revision: u8,
    target: u32,
    primed: bool,
    deferred: u8,
    // Missing catalog fields in [tempo, key] order. Keep across seeks.
    detect: [bool; 2],
    #[cfg(target_os = "none")]
    estimate_changed: bool,
    detail: Option<Detail>,
    detail_file: Option<File>,
    estimate: &'a mut Estimate,
    crossover: wavegraph_media::waveform::Crossover,
    bookmarks: seek::Bookmarks,
}

impl<'a> Reader<'a> {
    fn new(codec: &'a mut Workspace, pipe: &'a Pipe, estimate: &'a mut Estimate) -> Self {
        Self {
            codec,
            flac: None,
            raw: None,
            pipe,
            start: None,
            cursor: None,
            revision: 0,
            target: 0,
            primed: false,
            deferred: 0,
            detect: [true; 2],
            #[cfg(target_os = "none")]
            estimate_changed: false,
            detail: None,
            detail_file: None,
            estimate,
            crossover: wavegraph_media::waveform::Crossover::ZERO,
            bookmarks: seek::Bookmarks::EMPTY,
        }
    }

    fn rewind(&mut self, revision: u8) {
        // This entry point installs a new file. A seek inside it uses
        // rewind_decoder directly and keeps its packet index.
        if !matches!(self.codec, Workspace::Mp3(_)) {
            *self.codec = decoder();
        }
        self.revision = revision;
        self.primed = false;
        self.detail_file = self.detail.map(|d| d.anchor);
        *self.estimate = Estimate::EMPTY;
        self.crossover = wavegraph_media::waveform::Crossover::ZERO;
        access(self.pipe, Queue::rewind);
        self.rewind_decoder();
    }

    fn rewind_decoder(&mut self) {
        self.cursor = self.start;
        self.flac = None;
        self.raw = None;
        match self.codec {
            Workspace::Mp3(mp3) => mp3.reset_stream(),
            Workspace::Aac(aac) => aac.restart(0),
            Workspace::Flac(_) => {}
        }
    }

    /// During preroll, fetch the sector under the requested needle
    /// first. Refill its neighbors without following the scan cursor.
    fn next_detail(&self, ahead: u32) -> Option<(u32, u32)> {
        let detail = self.detail?;
        let seeking = !self.primed && self.target != 0;
        let (head, start, end, reverse) = access(self.pipe, |q| {
            let d = &q.trace.detail;
            let head = if seeking {
                q.trace.detail_row(self.target)
            } else {
                d.head
            };
            (head, d.first, d.end, q.backfill.is_some())
        });
        let block = |row| super::DetailWindow::block_start(row, detail.rgb);
        if (seeking || detail.rgb)
            && !(start..end).contains(&head)
            && head < detail.columns.div_ceil(2)
        {
            return Some((block(head), end));
        }
        // A 32-row reserve gives about 340 ms at 1.25x reverse. A
        // 768-row ring can hold the leading 300 rows, trailing 182,
        // and one sector of up to 256 without alternating evictions.
        let oldest = head.saturating_sub(HALF_WINDOW + if reverse { 32 } else { 0 });
        let first = if start > oldest {
            // The 150 rows behind a cue can span two color reads.
            // Prepend the block containing the first missing neighbor.
            // A short final read can leave start partway into a block.
            if (start..end).contains(&head) {
                block(start.saturating_sub(1))
            } else {
                block(oldest)
            }
        } else {
            end.max(block(oldest))
        };
        (first * 2 < detail.columns && first <= head + ahead).then_some((first, end))
    }

    /// Advance the validated detail cursor by at most one sector.
    async fn refill_detail<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        packet: &mut Packet,
    ) -> Result<bool, Error<D::Error>> {
        let Some((first, end)) = self.next_detail(2 * HALF_WINDOW) else {
            return Ok(false);
        };
        let (Some(detail), Some(file)) = (self.detail, self.detail_file.as_mut()) else {
            return Ok(false);
        };
        let width = if detail.rgb { 2 } else { 1 };
        let offset = first * 2;
        let skip = usize::from(detail.skip);
        let start = detail.anchor.position() + u64::from(detail.skip);
        let at = start + u64::from(offset * width);
        // A prepend leaves the file cursor before the surviving suffix.
        // Resume forward reads at the true end of that cached suffix.
        if first != end || (end != 0 && file.position() != at) {
            volume.seek(file, at).await?;
        } else if end == 0
            && skip != 0
            && volume.read_file(file, &mut packet[..skip]).await? != skip
        {
            return Err(Error::TruncatedFile);
        }
        let n = usize::try_from(((detail.columns - offset) * width).min(512)).expect("sector");
        if volume.read_file(file, &mut packet[..n]).await? != n {
            return Err(Error::TruncatedFile);
        }
        // Collapse in place outside the audio lock. The two-byte
        // entries have already been validated against the tag length.
        let columns = if detail.rgb {
            for i in 0..n / 2 {
                packet[i] = super::color_column([packet[2 * i], packet[2 * i + 1]]);
            }
            n / 2
        } else {
            n
        };
        // Keep the taller column's own color, including an odd tail.
        for i in 0..columns.div_ceil(2) {
            let a = packet[2 * i];
            let b = packet[(2 * i + 1).min(columns - 1)];
            packet[i] = if super::prefer_peak(a, b) { b } else { a };
        }
        access(self.pipe, |q| {
            let prior = q.trace.detail.first;
            if first != end {
                q.trace.detail.first = first;
            }
            q.trace.detail.end = first;
            q.trace.detail.rgb = detail.rgb;
            q.trace
                .detail
                .append(&packet[..columns.div_ceil(2)], detail.columns.div_ceil(2));
            // A connected prepend replaces only the oldest sector.
            // Retain every consecutive row still backed by the ring.
            if first < prior && q.trace.detail.end >= prior {
                q.trace.detail.end = end.min(first + super::DETAIL_BINS);
            }
        });
        Ok(true)
    }
}

enum Outcome {
    Frame(usize),
    Primed,
    End,
    Unsupported(Format),
    Failed,
}

/// ISO/IEC 11172-3 gives a Layer III frame length in bytes of
/// floor(144 * bitrate / sample_rate) + padding. At 320 kb/s and
/// 44.1 kHz this is at most 1045, including the four-byte header.
const MP3_BYTES: usize = 1045;

// A verbatim 24-bit stereo block needs 4608 * 6 = 27648 bytes
// plus framing. Leave space for two bytes of next-frame sync.
const LIMIT: usize = 28 * 1024;
type Packet = [u8; LIMIT + 2];

#[allow(
    clippy::too_many_arguments,
    reason = "Borrow the shared packet and PCM planes independently of the active reader."
)]
async fn read_frame<D: BlockDevice>(
    volume: &mut Volume<D>,
    file: &mut File,
    packet: &mut Packet,
    codec: &mut Workspace,
    stream: &mut Option<flac::Stream>,
    raw: &mut Option<pcm::Stream>,
    pcm: &mut Planes,
    prime_mp3: bool,
) -> Result<Outcome, Error<D::Error>> {
    if let Some(flac) = stream {
        return flac.next(volume, file, packet, pcm).await;
    }
    let first = file.position() == 0;
    if let Some(track) = raw {
        return track.next(volume, file, packet, pcm).await;
    }
    if let Workspace::Aac(aac) = codec
        && aac.is_mp4()
    {
        return aac.next_mp4(volume, file, packet, pcm).await;
    }
    if file.position() == file.size() {
        return Ok(Outcome::End);
    }
    if volume.read_file(file, &mut packet[..4]).await? != 4 {
        return Ok(Outcome::Failed);
    }

    // ID3v2.2 through v2.4 use four synchsafe bytes (7 bits each).
    // The size excludes the header and the optional v2.4 footer.
    if file.position() == 4 && &packet[..3] == b"ID3" {
        if !(2..=4).contains(&packet[3])
            || volume.read_file(file, &mut packet[4..10]).await? != 6
            || packet[6..10].iter().any(|b| *b >= 128)
        {
            return Ok(Outcome::Failed);
        }
        let body = packet[6..10]
            .iter()
            .fold(0_u64, |n, b| (n << 7) | u64::from(*b));
        let footer = packet[3] == 4 && packet[5] & 16 != 0;
        let offset = 10 + body + 10 * u64::from(footer);
        if offset + 4 > file.size() {
            return Ok(Outcome::Failed);
        }
        volume.seek(file, offset).await?;
        if volume.read_file(file, &mut packet[..4]).await? != 4 {
            return Ok(Outcome::Failed);
        }
    }
    if &packet[..3] == b"TAG" && file.size() - file.position() == 124 {
        return Ok(Outcome::End);
    }

    if matches!(codec, Workspace::Aac(_))
        || (first && packet[0] == 0xff && packet[1] & 0xf6 == 0xf0)
    {
        return aac::adts(volume, file, packet, pcm, codec).await;
    }
    // An ordinary ISO BMFF file begins with the byte count of ftyp.
    if first && file.position() == 4 && packet[0] == 0 {
        return aac::mp4(volume, file, packet, pcm, codec).await;
    }
    if first && &packet[..4] == b"fLaC" {
        if !matches!(codec, Workspace::Flac(_)) {
            *codec = Workspace::Flac(seek::Index::EMPTY);
        }
        let Workspace::Flac(index) = codec else {
            unreachable!()
        };
        return flac::start(volume, file, packet, pcm, stream, index).await;
    }
    if first && matches!(&packet[..4], b"RIFF" | b"FORM") {
        return pcm::start(volume, file, packet, pcm, raw).await;
    }

    // Each recording establishes one stereo layout and sample rate.
    // Bitrate and padding may still vary from packet to packet.
    // The first 15 bits must encode sync, MPEG-1, and Layer III. Either
    // value of the final protection bit is valid.
    if packet[0] != 0xff || packet[1] & 0xfe != 0xfa {
        let format = match &packet[..4] {
            b"RF64" => Format::Encoding,
            b"OggS" => Format::Ogg,
            _ => Format::Other,
        };
        return Ok(Outcome::Unsupported(format));
    }
    let Ok(info) = Mp3FrameInfo::parse([packet[0], packet[1], packet[2], packet[3]]) else {
        return Ok(Outcome::Unsupported(Format::Other));
    };
    if clock(info.spec.rate).is_none() {
        return Ok(Outcome::Unsupported(Format::Rate(info.spec.rate)));
    }
    if info.spec.channels != 2 {
        return Ok(Outcome::Unsupported(Format::Channels));
    }
    if info.frames != FRAME || !(4..=MP3_BYTES).contains(&info.frame_len) {
        return Ok(Outcome::Unsupported(Format::Other));
    }
    let payload = &mut packet[4..info.frame_len];
    if volume.read_file(file, payload).await? != payload.len() {
        return Ok(Outcome::Failed);
    }
    // FLAC reserves 4608 words per channel. MP3 emits at most 1152,
    // leaving room for both channels of synthesis scratch in one tail.
    // The decks take turns decoding, so only the history is per deck.
    const { assert!(BLOCK - FRAME >= Mp3FrameDecoder::PRIME_SCRATCH_LEN) };
    let [left, right] = pcm;
    let (left, tail) = left.split_at_mut(FRAME);
    let scratch = bytemuck::cast_slice_mut(tail);
    let Workspace::Mp3(codec) = codec else {
        return Ok(Outcome::Failed);
    };
    if prime_mp3 {
        let primed = codec.prime_with_scratch(&packet[..info.frame_len], scratch);
        return Ok(match primed {
            Ok(()) => Outcome::Primed,
            Err(_) => Outcome::Failed,
        });
    }
    let mut floats = [left, &mut right[..FRAME]].map(bytemuck::cast_slice_mut);
    Ok(
        match codec.decode_with_scratch(&packet[..info.frame_len], &mut floats, scratch) {
            Ok(FRAME) => Outcome::Frame(FRAME),
            _ => Outcome::Failed,
        },
    )
}

/// Select the deck's source clock. A true flag selects 48 kHz.
/// Reject other rates at the header. Downsampling after the read
/// still costs the full USB bandwidth while the other deck plays.
fn clock(hz: u32) -> Option<bool> {
    match hz {
        44_100 => Some(false),
        48_000 => Some(true),
        _ => None,
    }
}

/// Quantize a producer run to the shared seven-hue DJ palette.
fn hue(crossover: &mut wavegraph_media::waveform::Crossover, samples: &[i16], rate48: bool) -> u8 {
    // Analyze the mid channel before tempo and effects. Dropping
    // 16 fractional bits leaves at most 65535 units per band per frame.
    // At most 64 frames contribute to a single producer run.
    let mut sum = [0_u32; 3];
    for &sample in samples {
        for (total, level) in sum.iter_mut().zip(crossover.rectify(sample, rate48)) {
            *total += level >> 16;
        }
    }
    wavegraph_dj_core::compact_hue(sum)
}

/// Keep left and right independent from decoder to ring. Only the
/// analysis side chain receives the mid signal (L + R) / 2.
#[allow(
    clippy::cast_possible_truncation,
    reason = "The top 16 bits and widened mean fit PCM16. Float casts saturate at both rails."
)]
fn publish(
    pcm: &Planes,
    frames: usize,
    integer: bool,
    pipe: &Pipe,
    x: usize,
    mut analyze: impl FnMut(&[i16]) -> u8,
) {
    // A pull transfers samples from len to consumed. Their sum is
    // the producer's absolute sample number even if the DAC interrupts.
    // Match the saturating elapsed-time counter on very long tracks.
    let mut pos = access(pipe, |q| q.decoder_end());
    let mut at = 0;
    while at < frames {
        let offset = usize::from(pos.to_le_bytes()[0] & 63);
        let next = (at + 64 - offset).min(frames);
        let left = &pcm[0][at..next];
        let right = &pcm[1][at..next];
        let mut chunk = [[0_i16; 2]; 64];
        let mut mid = [0_i16; 64];
        let mut peak = 0;
        for (i, (&a, &b)) in left.iter().zip(right).enumerate() {
            // FLAC and PCM are left justified. AAC and MP3 use normalized
            // floats, so -1 maps to -32768 and +1 saturates at 32767.
            let [l, r] = if integer {
                [a, b].map(|s| (s >> 16) as i16)
            } else {
                [a, b].map(|s| (f32::from_bits(s.cast_unsigned()) * 32768.0) as i16)
            };
            chunk[i] = [l, r];

            // Antiphase material can cancel in the mid channel. Measure
            // height on both originals and widen before averaging.
            peak = peak.max(l.unsigned_abs()).max(r.unsigned_abs());
            mid[i] = ((i32::from(l) + i32::from(r)) >> 1) as i16;
        }
        let color = analyze(&mid[..left.len()]);
        let level = u8::try_from(peak.div_ceil(1024).min(31)).expect("five bits");
        let column = if level == 0 { 0 } else { level | (color << 5) };
        access(pipe, |queue| {
            queue.feed(pos, x, column, &chunk[..left.len()]);
        });
        pos = pos.saturating_add(u32::try_from(left.len()).expect("one column"));
        at = next;
    }
}

pub(crate) struct Player<'a> {
    readers: [Reader<'a>; 2],
    pcm: &'a mut Planes,
    packet: &'a mut Packet,
    next: usize,
}

// A FLAC packet can add 4,608 frames where MPEG adds 1,152. Compare
// playback time, not packet counts. Once both decks have 200 ms in hand
// they tie, restoring round robin even if one is still loading or seeking.
const LEAD_MS: u32 = 200;

// With full history, the ring holds 9,600 frames ahead of the head.
// Reserving one 4,608-frame FLAC packet leaves 4,992 frames, about
// 93 ms at 48 kHz and +12%.
// Another deck's read can consume much of that. Allow urgent waveform
// reads down to one preroll at that speed, 3456 / (48 * 1.12) = 64 ms.
const DETAIL_LEAD_MS: u32 = 64;
const _: () = assert!(DETAIL_LEAD_MS as usize == PREROLL * 1_000 / (48 * 1120));

fn queued_ms(pipe: &Pipe, tempo: i16) -> (u32, bool) {
    // A reverse stroke spends history and increases the forward queue.
    // Only the beginning of the track ends demand in that direction.
    let (len, rate48, eof) = access(pipe, |q| {
        if tempo < 0 {
            (q.history, q.trace.rate48, q.oldest() == 0)
        } else {
            (q.len, q.trace.rate48, q.eof || q.repeat.cached())
        }
    });
    // At rate R and tempo T per mille, L queued frames last
    // L * 1,000,000 / (R * T) ms. Cancel 100 with either source
    // rate to keep even a full ring times 10,000 inside a u32.
    let rate = if rate48 { 480 } else { 441 };
    let frames = u32::try_from(len).expect("bounded PCM ring");
    (
        frames * 10_000 / (rate * u32::from(tempo.unsigned_abs())),
        eof,
    )
}

fn lead_ms(pipe: &Pipe, tempo: i16) -> u32 {
    if tempo == 0 {
        return LEAD_MS;
    }
    let (ms, eof) = queued_ms(pipe, tempo);
    if eof { LEAD_MS } else { ms.min(LEAD_MS) }
}

// The panel overrides the motor. Reserve for the fastest reverse wheel
// speed even between packets. Zero means this deck can yield its turn.
fn travel_rate(d: &Settings, wheel: Backspin) -> i16 {
    if d.usb_audio != State::Ready {
        return 0;
    }
    match d.scrub.signum() {
        -1 => -1_250,
        1 => 1_250,
        _ if wheel.active(d) => -2_000,
        _ if d.playing && !d.hold => d.motor_rate(),
        _ => 0,
    }
}

/// The LCD and both decoders run on CPU0. At the normal 60 Hz drawing
/// rate, a 200 ms lead spans twelve updates. Below that, give USB more
/// time by leaving at least 30 ms between paints. Under 100 ms, a single
/// FLAC packet can exhaust the other deck. Leave at least 60 ms then.
/// A reverse fill cannot guarantee a 200 ms lead. Return
/// to full speed once a waveform read is safe, slowing to 60 ms below
/// half that reserve. Keep the partner's forward thresholds unchanged.
#[cfg(any(target_os = "none", test))]
fn display_delay(ms: u32, reverse: bool) -> u32 {
    let full = if reverse { DETAIL_LEAD_MS } else { LEAD_MS };
    if ms < full / 2 {
        6
    } else if ms < full {
        3
    } else {
        0
    }
}

/// Report actual lead even on paused decks. An end of file cannot be
/// refilled, so leave the display at full speed for that final tail.
#[cfg(target_os = "none")]
pub(crate) fn display_budget(decks: &[Settings; 2], status: &mut crate::Status) -> u32 {
    status.trial_ms = critical_section::with(|cs| LAST_LOAD.borrow(cs).get());
    let mut delay = 0;
    for i in 0..2 {
        let d = &decks[i];
        let rate = travel_rate(d, access(&PIPES[i], |q| q.backspin));
        let (lead, eof) = queued_ms(&PIPES[i], if rate == 0 { d.motor_rate() } else { rate });
        if rate != 0 && !eof {
            delay = delay.max(display_delay(lead, rate < 0));
        }
        status.buffer_ms[i] = u16::try_from(lead).expect("less than a second buffered");
        (status.supply_ms[i], status.sources[i]) =
            access(&PIPES[i], |q| (q.supply.ms, q.source_tag()));
    }
    delay
}

impl Player<'static> {
    /// Allocate each decoder directly in uninitialized static RAM. Avoid
    /// putting a stereo decoder pair into either stack or the flash image.
    #[cfg(target_os = "none")]
    #[inline(never)]
    pub fn take() -> Self {
        use static_cell::{ConstStaticCell, StaticCell};
        static A: StaticCell<Workspace> = StaticCell::new();
        static B: StaticCell<Workspace> = StaticCell::new();
        static ANALYSIS: StaticCell<[Estimate; 2]> = StaticCell::new();
        let [a, b] = ANALYSIS.init_with(|| [const { Estimate::EMPTY }; 2]);
        static PCM: ConstStaticCell<Planes> = ConstStaticCell::new([[0; BLOCK]; 2]);
        static PACKET: ConstStaticCell<Packet> = ConstStaticCell::new([0; LIMIT + 2]);
        Self {
            readers: [
                Reader::new(A.init_with(decoder), &PIPES[0], a),
                Reader::new(B.init_with(decoder), &PIPES[1], b),
            ],
            pcm: PCM.take(),
            packet: PACKET.take(),
            next: 0,
        }
    }
}

/// One temporary codec history shared by both samples of a proposed mix.
/// The browser lends its page buffers until LOAD completes or is cancelled.
pub(crate) struct Trial(Workspace);

impl Trial {
    pub(crate) fn new() -> Self {
        Self(decoder())
    }
}

impl Workspace {
    fn format(&self, flac: Option<&flac::Stream>, raw: Option<&pcm::Stream>) -> (Decoder, bool) {
        if let Some(s) = flac {
            return (Decoder::Flac, s.rate48);
        }
        if let Some(s) = raw {
            return (Decoder::Pcm, s.rate48);
        }
        match self {
            Self::Aac(aac) => (Decoder::Aac, aac.rate() == 48_000),
            Self::Mp3(mp3) => (Decoder::Mp3, mp3.spec().is_some_and(|s| s.rate == 48_000)),
            Self::Flac(_) => unreachable!("a FLAC frame establishes its own format"),
        }
    }
}

// A busy deck can take precedence over a LOAD. Keep this notice distinct
// from a pair that was actually measured and found too slow.
const BUSY: &str = "Deck buffering - retry LOAD";
const TOO_SLOW: &str = "Unsupported track - USB too slow";
const PAIR_LIMIT: [&str; 2] = ["USB too slow beside A", "USB too slow beside B"];

/// Check the fastest persistent pitch even if both faders are down at
/// LOAD. Leave 100 ms/s for analysis and scheduling. An empty deck
/// contributes zero until there is a second file to measure.
fn load_notice(cost: [u16; 2], deck: usize) -> Option<&'static str> {
    // A source second costing m ms needs m * rate / 1000 ms per wall
    // second. Keep the factor of 1000 on both sides until comparison.
    const BUDGET: u32 = 900 * 1000;
    let rate = 1000 + u32::from(Settings::PITCH_LIMIT.unsigned_abs());
    let scaled = cost.map(|ms| u32::from(ms) * rate);
    if scaled[deck] > BUDGET {
        return Some(TOO_SLOW);
    }
    (scaled[0] + scaled[1] > BUDGET).then_some(PAIR_LIMIT[deck ^ 1])
}

impl Player<'_> {
    /// Time both files in deck order, including a paused partner. A live
    /// IN reading includes publication and analysis and resets on a seek,
    /// so comparing it with a dry run would depend on which file came first.
    pub(crate) async fn check_pair<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        input: &mut impl FnMut(&mut dyn FnMut(&mut Controls)),
        deck: usize,
        file: File,
        trial: &mut Trial,
        mut cycles: impl FnMut() -> u32,
    ) -> Result<Option<&'static str>, Error<D::Error>> {
        let other = deck ^ 1;
        let mut files = [self.readers[other].start; 2];
        files[deck] = Some(file);
        let mut cost = [0; 2];
        for (i, slot) in files.into_iter().enumerate() {
            let Some(mut cursor) = slot else { continue };
            // Keep the reservoir, overlap, and container cursors between
            // packets of one file. Start the next file from a clean slot.
            trial.0 = decoder();
            let mut flac: Option<flac::Stream> = None;
            let mut raw = None;
            let mut warm = false;
            let mut intro = flac::Intro::default();
            let mut meter = Supply::default();
            let mut windows = 0;
            loop {
                // Between packets give the live deck first claim on USB.
                // A large FLAC block can exhaust the available space just
                // below 100 ms. Do not wait for a refill that cannot fit.
                const REFILLS: usize = 6;
                for attempt in 0..=REFILLS {
                    let live = &self.readers[other];
                    let mut playing = [false; 2];
                    input(&mut |c| playing = c.decks.map(|d| d.playing));
                    if playing[deck] {
                        return Ok(Some(["A PLAYING", "B PLAYING"][deck]));
                    }
                    if live.start.is_none() || !playing[other] {
                        break;
                    }
                    let (lead, eof) = queued_ms(live.pipe, 1120);
                    let full = live.flac.as_ref().is_some_and(|s| {
                        access(live.pipe, |q| q.len + s.block + HISTORY > CAPACITY)
                    });
                    if live.primed && (eof || lead >= 100 || full) {
                        break;
                    }
                    if attempt == REFILLS || !self.pump(volume, input).await? {
                        return Ok(Some(BUSY));
                    }
                }

                // Recheck PLAY and restore the live reserve after the
                // last packet too, before the new deck starts priming.
                if windows == 2 {
                    if let Some(stream) = &flac {
                        let floor = stream
                            .read_floor(volume, cursor, self.packet, &mut cycles)
                            .await?;
                        cost[i] = cost[i].max(floor);
                        flac = None;
                        // Also replenish the live queue after the rate sample.
                        continue;
                    }
                    break;
                }

                // Exclude header parsing and one whole packet from each
                // measurement. Count real source frames, since AAC emits
                // 1024, MP3 emits 1152, and FLAC block sizes vary.
                let mark = warm.then(&mut cycles);
                let frame = read_frame(
                    volume,
                    &mut cursor,
                    self.packet,
                    &mut trial.0,
                    &mut flac,
                    &mut raw,
                    self.pcm,
                    false,
                )
                .await?;
                let frames = match frame {
                    Outcome::Frame(frames) => frames,
                    // A short clip cannot exempt its partner from testing.
                    Outcome::End => break,
                    // Keep the normal format and sample-rate notices.
                    _ => return Ok(None),
                };
                if frames == 0 {
                    return Ok(None);
                }
                if let Some(start) = mark {
                    let elapsed = cycles().wrapping_sub(start);
                    if let Some(stream) = &flac
                        && intro.skip(stream, cursor)
                    {
                        embassy_futures::yield_now().await;
                        continue;
                    }
                    let (_, rate48) = trial.0.format(flac.as_ref(), raw.as_ref());
                    meter.record(elapsed, 0, frames, rate48);
                    if meter.primed() {
                        // The faster window can be a cache hit. Budget for
                        // the longer of the two observed service times.
                        cost[i] = cost[i].max(meter.ms[0]);
                        meter = Supply::default();
                        windows += 1;
                    }
                } else if let Some(stream) = &flac {
                    intro = flac::Intro::after_first(stream, cursor);
                }
                warm = true;
                embassy_futures::yield_now().await;
            }
        }
        #[cfg(target_os = "none")]
        critical_section::with(|cs| LAST_LOAD.borrow(cs).set(Some(cost)));
        Ok(load_notice(cost, deck))
    }

    pub fn install(&mut self, index: usize, file: File, revision: u8, detect: [bool; 2]) {
        let reader = &mut self.readers[index];
        access(reader.pipe, Queue::reset);
        reader.detail = None;
        reader.detect = detect;
        reader.bookmarks = seek::Bookmarks::EMPTY;
        reader.start = Some(file);
        reader.deferred = 0;
        reader.target = 0;
        reader.rewind(revision);
        self.next = index;
    }

    /// Seed only the live estimates. The decoder still analyzes the track,
    /// so an old hint can never replace export metadata or a fresh result.
    #[cfg(target_os = "none")]
    pub fn seed(&mut self, i: usize, bpm: u32, key: &'static str) {
        let reader = &mut self.readers[i];
        reader.estimate_changed = false;
        access(reader.pipe, |q| {
            q.trace.bpm = bpm;
            q.trace.key = (!key.is_empty()).then_some(key);
        });
    }

    #[cfg(target_os = "none")]
    pub fn take_estimate(&mut self, i: usize) -> Option<(u32, &'static str)> {
        let reader = &mut self.readers[i];
        core::mem::take(&mut reader.estimate_changed).then(|| {
            access(reader.pipe, |q| {
                (q.trace.bpm, q.trace.key.unwrap_or_default())
            })
        })
    }

    /// ANLZ times count milliseconds. Wait for the first decoded packet
    /// before treating the queue's default 44.1 kHz as an actual rate.
    /// A zero length means the decoder does not yet know the track end.
    pub(crate) fn cue_clock(&self, index: usize) -> Option<(u32, u32)> {
        access(self.readers[index].pipe, |q| {
            (!matches!(q.decoder, Decoder::Idle)).then(|| (q.trace.rate(), q.trace.frames))
        })
    }

    pub fn attach(&mut self, index: usize, detail: Detail) {
        let reader = &mut self.readers[index];
        if reader.start.is_some() {
            reader.detail = Some(detail);
            reader.detail_file = Some(detail.anchor);
        }
    }

    pub fn clear(&mut self) {
        #[cfg(target_os = "none")]
        critical_section::with(|cs| LAST_LOAD.borrow(cs).set(None));
        for reader in &mut self.readers {
            reader.start = None;
            reader.cursor = None;
            reader.detail = None;
            reader.detail_file = None;
            reader.flac = None;
            reader.raw = None;
            reader.bookmarks = seek::Bookmarks::EMPTY;
            access(reader.pipe, Queue::reset);
        }
    }

    // At 48 kHz and +12% bend plus tempo, the ring can hold
    // 9600 / (48000 * 1.12) = 178 ms. Two 4096-frame FLAC packets
    // give 152 ms, and a third cannot fit. Let a paused deck in that
    // state prefetch a folder by accepting a 150 ms lead.
    pub(crate) fn can_prefetch(&self) -> bool {
        self.readers.iter().all(|r| {
            if r.start.is_none() {
                return true;
            }
            let (ms, eof) = queued_ms(r.pipe, 1120);
            r.primed && (eof || ms >= 150)
        })
    }

    /// A short playing queue may borrow three consecutive turns. After
    /// a missed block, finish priming a lone forward motor before the
    /// other deck resumes a search or a reverse fill.
    /// Return the index of a waveform that can precede the next
    /// audio packet. A speculative refill must never displace an
    /// urgent one on the other deck.
    fn prioritize(
        &mut self,
        input: &mut impl FnMut(&mut dyn FnMut(&mut Controls)),
    ) -> Option<usize> {
        let next = self.next;
        let other = next ^ 1;
        let mut rates = [0; 2];
        let mut pending = false;
        let wheels = self
            .readers
            .each_ref()
            .map(|r| access(r.pipe, |q| q.backspin));
        input(&mut |controls| {
            for (i, d) in controls.decks.iter().enumerate() {
                let r = &self.readers[i];
                pending |= d.usb_audio == State::Seeking
                    && (r.primed || r.revision != d.cue || u64::from(r.target) != d.seek);
                rates[i] = travel_rate(d, wheels[i]);
            }
        });
        // After an underrun a forward deck consumes no PCM until it has
        // PREROLL frames. An empty reverse seam can otherwise take four
        // turns between successive MP3 reads. Exclude backfills because
        // decoding retained samples would not advance the queue.
        for i in [next, other] {
            if rates[i] > 0
                && rates[i ^ 1] <= 0
                && access(self.readers[i].pipe, |q| {
                    q.refilling && q.len < PREROLL && !q.eof && q.backfill.is_none()
                })
            {
                self.next = i;
                return None;
            }
        }
        if self.readers[next].deferred >= 3 {
            return None;
        }
        let lead = lead_ms(self.readers[other].pipe, rates[other]);
        let next_lead = lead_ms(self.readers[next].pipe, rates[next]);
        let available = lead.min(next_lead);
        // Accept a replacement cue before spending a turn on the old
        // destination. Once accepted, keep servicing the playing deck's
        // waveform even if its partner has many packets left to scan.
        if !pending && available >= DETAIL_LEAD_MS {
            let settled = self.readers.iter().all(|r| r.start.is_none() || r.primed);
            // The visible half spans two seconds. Request a refill
            // with one second to spare, or two when audio is healthy.
            // At most 300 + 256 new rows leave 212 of 768 for history.
            let urgent = HALF_WINDOW + 75;
            for ahead in [urgent, 2 * HALF_WINDOW] {
                if ahead > urgent && (!settled || available < LEAD_MS) {
                    break;
                }
                for primed in [true, false] {
                    if let Some(i) = self.readers.iter().position(|r| {
                        r.primed == primed
                            && (primed || r.target != 0)
                            && r.next_detail(ahead).is_some()
                    }) {
                        return Some(i);
                    }
                }
            }
        }
        if lead < next_lead && self.readers[next].start.is_some() {
            self.readers[next].deferred += 1;
            self.next = other;
        }
        None
    }

    /// Pick a deck at each packet boundary. A full queue must not
    /// delay its neighbor. A change of cue during I/O invalidates
    /// the pending result before it can play.
    pub async fn pump<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        input: &mut impl FnMut(&mut dyn FnMut(&mut Controls)),
    ) -> Result<bool, Error<D::Error>> {
        self.pump_with_demand(volume, input, None).await
    }

    pub(crate) async fn pump_with_demand<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        input: &mut impl FnMut(&mut dyn FnMut(&mut Controls)),
        demand: Option<&core::cell::Cell<Option<super::PcmDemand>>>,
    ) -> Result<bool, Error<D::Error>> {
        let detail_first = self.prioritize(input);
        let audio_turns = if detail_first.is_some() { 0 } else { 2 };
        for _ in 0..audio_turns {
            let i = self.next;
            self.next ^= 1;
            let reader = &mut self.readers[i];
            reader.deferred = 0;
            if reader.start.is_none() {
                continue;
            }
            let mut cue = 0;
            let mut target = 0;
            let mut seeking = false;
            let mut backward = false;
            let mut looping = None;
            let wheel = access(reader.pipe, |q| q.backspin);
            input(&mut |controls| {
                let d = &controls.decks[i];
                backward = travel_rate(d, wheel) < 0;
                looping = d.beat_loop;
                cue = d.cue;
                target = u32::try_from(d.seek).unwrap_or_default();
                seeking = d.usb_audio == State::Seeking;
            });
            // A slow drive can span a full turn of the revision counter.
            // Check the requested position as well. Even a repeated cue
            // at the same target must leave Seeking once it is buffered.
            let changed =
                reader.revision != cue || reader.target != target || (seeking && reader.primed);
            if let Some(span) = looping
                && access(reader.pipe, |q| {
                    q.consumed >= span.end.get()
                        || (q.trace.frames != 0 && q.trace.frames < span.end.get())
                })
            {
                // A late press or the real end of the file can leave
                // less than the requested interval. Never latch a pad
                // that cannot repeat, or cancel a newer press.
                input(&mut |controls| {
                    let d = &mut controls.decks[i];
                    if d.beat_loop == looping {
                        d.beat_loop = None;
                    }
                });
                looping = None;
            }
            if !reader.prepare_loop(looping) {
                continue;
            }
            if changed && reader.jump(cue, target) {
                // A buffered recall needs neither USB nor decoder work.
                // Never publish the result over a more recent request.
                input(&mut |controls| {
                    let d = &mut controls.decks[i];
                    if d.cue == cue && d.seek == u64::from(target) {
                        d.usb_audio = State::Ready;
                    }
                });
                return Ok(true);
            }
            if changed && seeking && target != 0 && reader.next_detail(HALF_WINDOW).is_some() {
                // The target now belongs to this reader. Recheck the
                // partner's lead and fetch visible detail before decoding.
                return Ok(true);
            }

            if backward && !changed && reader.primed && !reader.backspin() {
                continue;
            }
            let (len, eof, prime_mp3) = access(reader.pipe, |q| {
                let scan = seeking && !reader.primed && q.scan_mp3(target);
                (q.len, q.eof, scan || q.prime_mp3())
            });
            if eof {
                if len == 0 {
                    // Re-prime at the beginning, paused. No sample from
                    // the next traversal may follow the last automatically.
                    input(&mut |controls| {
                        let d = &mut controls.decks[i];
                        if d.cue == cue && d.seek == u64::from(target) {
                            let stopped = d.playing;
                            d.playing = false;
                            d.jump(0);
                            if stopped {
                                controls.follow_transport();
                            }
                        }
                    });
                    return Ok(true);
                }
                continue;
            }
            // FLAC declares its maximum block size. The other formats
            // deliver at most one MPEG frame's worth of samples per turn.
            let reserve = reader.flac.as_ref().map_or(FRAME, |s| s.block);
            // A pull during the read can move the needle either way.
            // The sum of retained history and queued audio can only
            // shrink, keeping this reservation valid across the await.
            if !access(reader.pipe, |q| q.reserve(reserve)) {
                continue;
            }
            let Some(cursor) = reader.cursor.as_mut() else {
                continue;
            };
            #[cfg(target_os = "none")]
            let start = fm1::time::cycles();
            if let Some(slot) = demand {
                slot.set(
                    reader
                        .raw
                        .as_ref()
                        .and_then(|raw| raw.demand(cursor, i == 1)),
                );
            }
            let read = read_frame(
                volume,
                cursor,
                self.packet,
                reader.codec,
                &mut reader.flac,
                &mut reader.raw,
                self.pcm,
                prime_mp3,
            );
            #[cfg(not(target_os = "none"))]
            let result = read.await;
            // Measure gaps between polls separately. These include USB
            // service and scheduler latency. RUN includes interrupts
            // inside reader polls and excludes the USB host between them.
            #[cfg(target_os = "none")]
            let (result, waiting) = {
                let mut future = core::pin::pin!(read);
                let mut last = start;
                let mut gaps = 0_u32;
                let result = core::future::poll_fn(|cx| {
                    gaps = gaps.wrapping_add(fm1::time::cycles().wrapping_sub(last));
                    let result = future.as_mut().poll(cx);
                    last = fm1::time::cycles();
                    result
                })
                .await;
                (result, gaps)
            };
            if let Some(slot) = demand {
                slot.set(None);
            }
            let outcome = match result {
                Ok(outcome) => outcome,
                Err(Error::Device(e)) => return Err(Error::Device(e)),
                Err(_) => Outcome::Failed,
            };
            let state = match outcome {
                Outcome::Primed => {
                    // Keep the packet index without publishing discarded PCM.
                    // Yield to new requests even if a scan hits the FAT cache.
                    let end = access(reader.pipe, |q| {
                        #[cfg(target_os = "none")]
                        q.supply.record(
                            fm1::time::cycles().wrapping_sub(start),
                            waiting,
                            FRAME,
                            q.trace.rate48,
                        );
                        q.advance_preroll()
                    });
                    reader.remember(i, input, end, FRAME);
                    if seeking {
                        embassy_futures::yield_now().await;
                    }
                    return Ok(true);
                }
                Outcome::Frame(frames) => {
                    let flac = reader.flac.as_ref();
                    let raw = reader.raw.as_ref();
                    let (decoder, rate48) = reader.codec.format(flac, raw);
                    let integer = matches!(decoder, Decoder::Flac | Decoder::Pcm);
                    // PCM, M4A, and most FLAC files declare a frame count.
                    // After the first packet, total = emitted + remaining.
                    // Map the last emitted frame to a column, excluding
                    // tags and the variable compressed packet sizes.
                    let remaining = reader
                        .raw
                        .as_ref()
                        .map(|s| u64::from(s.remaining))
                        .or_else(|| reader.flac.as_ref().and_then(|s| s.remaining))
                        .or_else(|| match &*reader.codec {
                            Workspace::Aac(aac) => aac.remaining(),
                            _ => None,
                        });
                    let (at, size) = if let Some(left) = remaining {
                        let emitted = access(reader.pipe, |q| {
                            u64::from(q.decoder_end()) + u64::try_from(frames).expect("packet")
                        });
                        (emitted, emitted + left)
                    } else {
                        (cursor.position(), cursor.size())
                    };
                    if !reader.primed {
                        access(reader.pipe, |q| {
                            q.decoder = decoder;
                            q.trace.rate48 = rate48;
                            if remaining.is_some() {
                                q.trace.frames = u32::try_from(size).unwrap_or_default();
                            }
                        });
                    }
                    let x = (at.saturating_sub(1) * 234) / size;
                    let x = usize::try_from(x).unwrap_or_default();
                    publish(self.pcm, frames, integer, reader.pipe, x, |samples| {
                        // Short reverse fills and discarded seek prefixes
                        // cannot train a stable tempo or key. Keep the last
                        // good estimates until playback can resume.
                        if !backward && !seeking && looping.is_none() {
                            reader.estimate.push(samples, rate48, reader.detect);
                        }
                        hue(&mut reader.crossover, samples, rate48)
                    });
                    // Each discontinuity starts a fresh analysis segment.
                    // Retain previous answers until fresh evidence arrives.
                    let bpm = reader.estimate.bpm();
                    let key = reader.estimate.key();
                    let (lead, end, changed_bpm) = access(reader.pipe, |q| {
                        #[cfg(target_os = "none")]
                        q.supply.record(
                            fm1::time::cycles().wrapping_sub(start),
                            waiting,
                            frames,
                            rate48,
                        );
                        let changed_bpm = bpm != 0 && bpm != q.trace.bpm;
                        #[cfg(target_os = "none")]
                        {
                            reader.estimate_changed |=
                                changed_bpm || (!key.is_empty() && Some(key) != q.trace.key);
                        }
                        if changed_bpm {
                            q.trace.bpm = bpm;
                        }
                        if !key.is_empty() {
                            q.trace.key = Some(key);
                        }
                        // Until the request is primed, each turn skips the
                        // inaudible prefix and keeps the exact suffix. A
                        // moving platter may change target between turns.
                        let end = q.decoder_end();
                        if !reader.primed && q.consumed < target {
                            q.advance_to(target.min(end));
                        }
                        (q.len, end, changed_bpm)
                    });
                    if changed_bpm {
                        input(&mut |controls| controls.estimate_bpm(i, bpm));
                    }
                    reader.remember(i, input, end, frames);
                    if lead < PREROLL {
                        if seeking {
                            State::Seeking
                        } else {
                            State::Loading
                        }
                    } else {
                        State::Ready
                    }
                }
                Outcome::End if len != 0 || reader.primed || target != 0 => {
                    access(reader.pipe, |q| {
                        q.eof = true;
                        q.trace.frames = q.producer();
                    });
                    State::Ready
                }
                Outcome::Unsupported(format) if !reader.primed || format == Format::Packet => {
                    State::Unsupported(format)
                }
                _ => State::Failed,
            };

            // Once live, leave the deck in Ready while the DAC waits
            // for its lead to recover. A cue still resets the transport.
            let rejected = matches!(state, State::Failed | State::Unsupported(_));
            if rejected {
                reader.start = None;
                reader.cursor = None;
                reader.detail = None;
                reader.detail_file = None;
                reader.flac = None;
                reader.raw = None;
                access(reader.pipe, Queue::reset);
            }
            if !reader.primed || rejected {
                reader.primed = state == State::Ready;
                input(&mut |controls| {
                    let d = &mut controls.decks[i];
                    if (d.cue == cue && d.seek == u64::from(target)) || reader.start.is_none() {
                        d.usb_audio = state;
                        if rejected {
                            let stopped = d.playing;
                            d.beat_loop = None;
                            d.playing = false;
                            controls.set_bpm(i, 0);
                            if stopped {
                                controls.follow_transport();
                            }
                        }
                    }
                });
            }
            embassy_futures::yield_now().await;
            return Ok(true);
        }
        // Both playing decks have a safe lead or neither reader could
        // supply audio. Check both again after just one detail sector.
        let first = detail_first.unwrap_or(0);
        for i in [first, first ^ 1] {
            let reader = &mut self.readers[i];
            match reader.refill_detail(volume, self.packet).await {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                Err(Error::Device(e)) => return Err(Error::Device(e)),
                Err(_) => {
                    reader.detail = None;
                    reader.detail_file = None;
                    access(reader.pipe, |q| q.trace.detail.total = 0);
                    // The catalog still advertises this export, but we
                    // won't be fetching another sector for it.
                    input(&mut |controls| controls.load_indicator[i] = false);
                }
            }
        }
        // A moving head can invalidate the prefetch decision. In that
        // case check audio again immediately instead of sleeping 8 ms.
        Ok(detail_first.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

    #[test]
    fn refill_lead_uses_source_rate_and_tempo_and_ties_above_200_ms() {
        assert_eq!(
            [0, 99, 100, 199, 200, 400].map(|ms| display_delay(ms, false)),
            [6, 6, 3, 3, 0, 0]
        );
        let pipe = Mutex::new(RefCell::new(Queue::new()));
        access(&pipe, |q| q.len = 8_820);
        assert_eq!(lead_ms(&pipe, 1000), 200);
        assert_eq!(lead_ms(&pipe, 1080), 185);
        access(&pipe, |q| q.trace.rate48 = true);
        assert_eq!(lead_ms(&pipe, 1000), 183);
        assert_eq!(lead_ms(&pipe, 920), 199);
        assert_eq!(lead_ms(&pipe, 0), 200);
        access(&pipe, |q| q.len = 9_600);
        assert_eq!(lead_ms(&pipe, 1000), 200);
        assert_eq!(queued_ms(&pipe, 920), (217, false));
        access(&pipe, |q| {
            q.len = 12;
            q.eof = true;
        });
        assert_eq!(lead_ms(&pipe, 1080), 200);
    }

    #[test]
    fn held_scrub_spends_history_even_while_paused_or_at_eof() {
        assert_eq!(
            [0, 31, 32, 63, 64].map(|ms| display_delay(ms, true)),
            [6, 6, 3, 3, 0]
        );
        let pipe = Mutex::new(RefCell::new(Queue::new()));
        access(&pipe, |q| {
            q.position(12_000);
            q.history = 1_200;
            q.len = 0;
            q.eof = true;
            q.trace.rate48 = true;
        });
        let mut deck = Controls::new().decks[0];
        deck.usb_audio = State::Ready;
        deck.scrub = -1;
        assert_eq!(lead_ms(&pipe, travel_rate(&deck, Backspin::IDLE)), 20);
        deck.playing = true;
        assert_eq!(lead_ms(&pipe, travel_rate(&deck, Backspin::IDLE)), 20);
        access(&pipe, |q| q.position(1_200));
        assert_eq!(lead_ms(&pipe, travel_rate(&deck, Backspin::IDLE)), LEAD_MS);
    }

    #[test]
    fn supply_normalizes_the_packet_crossing_one_source_second() {
        for (rate48, rate) in [(false, 44_100), (true, 48_000)] {
            let mut meter = Supply::default();
            meter.record(1_800_000, 600_000, rate / 10, rate48);
            assert_eq!(meter.ms, [750, 500]);
            for _ in 0..8 {
                meter.record(1_200_000, 600_000, rate / 10, rate48);
            }
            assert_eq!(meter.ms, [750, 500]);
            meter.record(840_000, 720_000, rate * 12 / 100, rate48);
            assert_eq!(meter.ms, [500, 250]);
            assert_eq!((meter.frames, meter.ticks), (0, [0; 2]));
        }
    }

    #[test]
    fn first_pcm_preroll_reports_a_slow_drive_without_wrapping() {
        let mut meter = Supply::default();
        meter.record(240_000_000, 120_000_000, FRAME, true);
        meter.record(0, 0, FRAME, true);
        assert_eq!(meter.ms, [0, 0]);
        meter.record(0, 0, FRAME, true);
        assert_eq!(meter.ms, [u16::MAX; 2]);
    }

    #[test]
    fn shorter_playing_queue_gets_priority_without_losing_a_pending_cue() {
        let mut frame = [0; 104];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x10, 0]);
        let data = frame.repeat(16);
        let files = [FileSpec {
            short: "TEST    MP3",
            name: "",
            long: false,
            data: &data,
        }];
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let file = volume.open_file("TEST.MP3").await.expect("track");
            let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
            let [mut a, mut b] = [decoder(), decoder()];
            let [mut first, mut second] = [const { Estimate::EMPTY }; 2];
            let mut player = Player {
                readers: [
                    Reader::new(&mut a, &pipes[0], &mut first),
                    Reader::new(&mut b, &pipes[1], &mut second),
                ],
                pcm: &mut [[0; BLOCK]; 2],
                packet: &mut [0; LIMIT + 2],
                next: 0,
            };
            let mut controls = Controls::new();
            for i in [1, 0] {
                assert!(controls.load_usb(i));
                player.install(i, file, controls.decks[i].cue, [false; 2]);
            }
            let mut pump = async |c: &mut Controls| {
                assert!(
                    player
                        .pump(&mut volume, &mut |f| f(c))
                        .await
                        .expect("packet")
                );
            };
            for _ in 0..6 {
                pump(&mut controls).await;
            }
            let queued = || pipes.each_ref().map(|p| access(p, |q| q.len));
            assert_eq!(queued(), [PREROLL; 2]);

            // A would be next, but B will run out first at +8%.
            for d in &mut controls.decks {
                d.playing = true;
            }
            controls.decks[1].pitch = 80;
            pump(&mut controls).await;
            assert_eq!(queued(), [3 * FRAME, 4 * FRAME]);
            pump(&mut controls).await;
            assert_eq!(queued(), [4 * FRAME; 2]);

            // B takes its own turn and up to three of A's, even when
            // both stay below the threshold. A's jump remains exact.
            controls.decks[0].jump(1_024);
            for _ in 0..4 {
                pump(&mut controls).await;
                assert_eq!(controls.decks[0].usb_audio, State::Seeking);
            }
            assert_eq!(queued(), [4 * FRAME, 8 * FRAME]);
            pump(&mut controls).await;
            assert_eq!(controls.decks[0].usb_audio, State::Ready);
            assert_eq!(access(&pipes[0], |q| q.consumed), 1_024);
            assert_eq!(queued(), [4 * FRAME - 1_024, 8 * FRAME]);
        });
    }

    #[test]
    fn reverse_after_short_monochrome_tail() {
        reverse_after_short_tail(false);
    }

    #[test]
    fn reverse_after_short_color_tail() {
        reverse_after_short_tail(true);
    }

    fn reverse_after_short_tail(rgb: bool) {
        // Fill two whole rings plus 100 rows. The last row has only
        // one column. Vary heights so a stale slot is distinguishable.
        const ROWS: u32 = 1636;
        let height = |row: u32| u8::try_from(row % 31 + 1).expect("five bits");
        let mut data = Vec::new();
        for column in 0..2 * ROWS - 1 {
            let h = height(column / 2);
            if rgb {
                data.extend((0xe000 | (u16::from(h) << 2)).to_be_bytes());
            } else {
                data.push(h);
            }
        }
        let files = [FileSpec {
            short: "ANLZ0000EXT",
            name: "",
            long: false,
            data: &data,
        }];
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let anchor = volume.open_file("ANLZ0000.EXT").await.expect("detail");
            let mut codec = decoder();
            let mut estimate = Estimate::EMPTY;
            let pipe = Mutex::new(RefCell::new(Queue::new()));
            let mut reader = Reader::new(&mut codec, &pipe, &mut estimate);
            reader.detail = Some(Detail {
                anchor,
                skip: 0,
                columns: 2 * ROWS - 1,
                rgb,
            });
            reader.detail_file = Some(anchor);
            reader.primed = true;
            let mut packet = [0; LIMIT + 2];
            // A jump can bypass the adjacent prepend. Jog one row at
            // a time, then reverse direction again and reread the tail.
            for row in (0..ROWS).chain((0..ROWS).rev()).chain(0..ROWS) {
                access(&pipe, |q| q.trace.position(row * 588));
                for _ in 0..7 {
                    if !reader
                        .refill_detail(&mut volume, &mut packet)
                        .await
                        .expect("read")
                    {
                        break;
                    }
                }
                assert!(reader.next_detail(2 * HALF_WINDOW).is_none());
                access(&pipe, |q| {
                    let detail = &q.trace.detail;
                    assert!(detail.ready(), "row {row}");
                    assert_eq!(detail.peak(row), Some(height(row)));
                    if row == ROWS - 1 {
                        assert_eq!((detail.first, detail.end), (868, ROWS));
                    }
                });
            }
        });
    }

    #[test]
    fn color_export_follows_a_stopped_needle_across_refills_in_both_directions() {
        use crate::browser::{Visual, analysis};

        // Start the first word on the final byte of a sector. Alternate
        // the taller column and leave the final red peak unpaired.
        const COUNT: u32 = 2 * 1200 + 1;
        let mut data = b"PMAI".to_vec();
        data.extend(487_u32.to_be_bytes());
        data.extend((511 + 2 * COUNT).to_be_bytes());
        data.resize(487, 0);
        data.extend(b"PWV5");
        for n in [24, 24 + 2 * COUNT, 2, COUNT, 0x0096_0305] {
            data.extend(n.to_be_bytes());
        }
        for index in 0..COUNT {
            let word: u16 = match index % 4 {
                0 => 0xe07c, // red, height 31
                3 => 0x03f8, // blue, height 30
                _ => 0x1c04, // green, height 1
            };
            data.extend(word.to_be_bytes());
        }
        let files = [FileSpec {
            short: "ANLZ0000EXT",
            name: "",
            long: false,
            data: &data,
        }];
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let detail = analysis::read(
                &mut volume,
                "/ANLZ0000.DAT".try_into().expect("path"),
                "a.flac",
                &mut Visual::default(),
                None,
                &mut async |_| Ok(()),
            )
            .await
            .expect("read")
            .0
            .expect("detail");
            assert!(detail.rgb);
            let mut codec = decoder();
            let mut estimate = Estimate::EMPTY;
            let pipe = Mutex::new(RefCell::new(Queue::new()));
            let mut reader = Reader::new(&mut codec, &pipe, &mut estimate);
            reader.detail = Some(detail);
            reader.detail_file = Some(detail.anchor);
            let mut packet = [0; LIMIT + 2];
            for row in [512_u32, 0, 256, 512, 768, 1024, 1200, 768, 512, 256, 0] {
                // A seek can land at the very first row of a read. The
                // two preceding reads must never evict that first row.
                reader.target = row * 588;
                access(&pipe, |q| q.trace.position(reader.target));
                for _ in 0..7 {
                    if !reader
                        .refill_detail(&mut volume, &mut packet)
                        .await
                        .expect("read")
                    {
                        break;
                    }
                    access(&pipe, |q| assert!(q.trace.detail.peak(row).is_some()));
                }
                assert!(reader.next_detail(2 * HALF_WINDOW).is_none());
                access(&pipe, |q| {
                    assert_eq!(q.source_tag()[1], b'C');
                    assert_eq!(q.trace.detail.total, 1201);
                    assert_eq!(q.trace.end, 0, "no audio decoded");
                    for offset in -150..150 {
                        if let Some(at) = row.checked_add_signed(offset).filter(|&at| at <= 1200) {
                            let peak = if at % 2 == 0 { 31 } else { (3 << 5) | 30 };
                            assert_eq!(q.trace.display_peak(at * 588, offset), Some(peak));
                        }
                    }
                });
            }
        });
    }

    #[test]
    fn exported_waveform_survives_sector_edges_scroll_wrap_and_cue() {
        use crate::browser::{Visual, analysis};
        // The first payload byte is alone at the end of sector two.
        // Three full reads and an odd tail span more than one ring.
        let mut data = b"PMAI".to_vec();
        data.extend(999_u32.to_be_bytes());
        data.extend((1023_u32 + 1751).to_be_bytes());
        data.resize(999, 0);
        data.extend(b"PWV3");
        for n in [24_u32, 24 + 1751, 1, 1751, 0] {
            data.extend(n.to_be_bytes());
        }
        data.extend((0..1751_u32).map(|i| {
            if i.is_multiple_of(2) {
                (i / 2 % 31).to_le_bytes()[0] + 1
            } else {
                0xe0
            }
        }));
        let files = [FileSpec {
            short: "ANLZ0000DAT",
            name: "",
            long: false,
            data: &data,
        }];
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let detail = analysis::read(
                &mut volume,
                "/ANLZ0000.DAT".try_into().expect("path"),
                "a.wav",
                &mut Visual::default(),
                None,
                &mut async |_| Ok(()),
            )
            .await
            .expect("read")
            .0
            .expect("detail");
            assert_eq!(
                (detail.anchor.position(), detail.skip, detail.columns),
                (512, 511, 1751)
            );
            let mut a = decoder();
            let mut b = decoder();
            let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
            let [mut first, mut second] = [const { Estimate::EMPTY }; 2];
            let mut player = Player {
                readers: [
                    Reader::new(&mut a, &pipes[0], &mut first),
                    Reader::new(&mut b, &pipes[1], &mut second),
                ],
                pcm: &mut [[0; BLOCK]; 2],
                packet: &mut [0; LIMIT + 2],
                next: 0,
            };
            let file = volume.open_file("ANLZ0000.DAT").await.expect("anchor");
            player.install(0, file, 0, [false; 2]);
            player.attach(0, detail);
            let mut d = Controls::new().decks[0];
            d.usb = true;
            d.usb_audio = State::Ready;
            d.playing = true;
            let mut out = Window::SILENT;
            for rate48 in [false, true] {
                let reader = &mut player.readers[0];
                reader.rewind(1);
                access(&pipes[0], |q| {
                    q.trace.rate48 = rate48;
                    let mut empty = Trace::EMPTY;
                    empty.rate48 = rate48;
                    assert_eq!(q.trace.window(), empty.window());
                });
                for at in [0, 64, 320, 576] {
                    access(&pipes[0], |q| {
                        while q.trace.detail.head < at {
                            q.len = CAPACITY - q.history;
                            q.pull(d, &mut out);
                            // At every DAC boundary between scheduled
                            // sector reads the LCD must still select
                            // ANLZ, without a one-frame switch to PCM.
                            assert!(q.trace.detail.ready());
                        }
                        q.len = 0;
                        q.pull(d, &mut out);
                        assert!(out.starved);
                        assert_eq!(q.trace.detail.head, at);
                    });
                    assert!(
                        reader
                            .refill_detail(&mut volume, player.packet)
                            .await
                            .expect("next 256 rows")
                    );
                    let t = access(&pipes[0], |q| q.trace);
                    assert!(t.detail.ready());
                    assert_eq!(t.detail.total, 876);
                    for offset in -150..150 {
                        let expected = at
                            .checked_add_signed(offset)
                            .map_or(0, |row| (row % 31).to_le_bytes()[0] + 1);
                        assert_eq!(t.column(offset), expected);
                    }
                }
                access(&pipes[0], |q| {
                    q.trace.detail.head = 875;
                    assert_eq!(q.trace.column(0), (875_u32 % 31 + 1).to_le_bytes()[0]);
                    assert_eq!(q.trace.column(1), 0);
                    assert_eq!(q.trace.cursor(), 233);
                    q.trace.detail.head = 876;
                    assert!(!q.trace.detail.ready());
                });

                // Jump past the first sector. Both sides of the new
                // needle must agree with the sequential read.
                reader.rewind(2);
                access(&pipes[0], |q| q.trace.detail.head = 576);
                for _ in 0..3 {
                    assert!(
                        reader
                            .refill_detail(&mut volume, player.packet)
                            .await
                            .expect("seek")
                    );
                }
                access(&pipes[0], |q| {
                    assert!(q.trace.detail.ready());
                    for offset in -150..150 {
                        let row = 576_u32.checked_add_signed(offset).expect("in range");
                        assert_eq!(q.trace.column(offset), (row % 31).to_le_bytes()[0] + 1);
                    }
                    q.trace.detail.head = 250;
                });
                assert!(
                    reader
                        .refill_detail(&mut volume, player.packet)
                        .await
                        .expect("reverse")
                );
                assert!(
                    !reader
                        .refill_detail(&mut volume, player.packet)
                        .await
                        .expect("the surviving sector is still cached")
                );
                access(&pipes[0], |q| {
                    assert_eq!(q.source_tag()[1], b'+');
                    assert_eq!(q.trace.column(0), (250_u32 % 31 + 1).to_le_bytes()[0]);
                    assert_eq!(q.trace.column(149), (399_u32 % 31 + 1).to_le_bytes()[0]);
                    q.trace.detail.head = 576;
                });
                assert!(
                    reader
                        .refill_detail(&mut volume, player.packet)
                        .await
                        .expect("resume from the cached end")
                );
                access(&pipes[0], |q| {
                    q.trace.detail.head = 875;
                    assert_eq!(q.trace.column(0), (875_u32 % 31 + 1).to_le_bytes()[0]);
                });
            }
            player.install(0, file, 2, [true; 2]);
            assert!(player.readers[0].detail_file.is_none());
            assert_eq!(access(&pipes[1], |q| q.trace.detail.end), 0);

            // Give urgent detail reads a turn below the old 200 ms
            // threshold, even with both decks playing from short queues.
            let mut controls = Controls::new();
            for (i, pipe) in pipes.iter().enumerate() {
                assert!(controls.load_usb(i));
                controls.decks[i].usb_audio = State::Ready;
                controls.decks[i].playing = true;
                player.install(i, file, controls.decks[i].cue, [false; 2]);
                player.readers[i].primed = true;
                access(pipe, |q| q.len = 7000);
            }
            assert!(!player.can_prefetch());
            for pipe in &pipes {
                access(pipe, |q| {
                    q.len = 2 * 4096;
                    q.trace.rate48 = true;
                });
            }
            assert!(player.can_prefetch());
            for pipe in &pipes {
                access(pipe, |q| {
                    q.history = HISTORY;
                    q.len = CAPACITY - HISTORY;
                    q.trace.rate48 = true;
                });
            }
            assert!(player.can_prefetch());
            for pipe in &pipes {
                access(pipe, |q| {
                    q.trace.rate48 = false;
                    q.history = 0;
                    q.len = 9_000;
                });
            }
            player.attach(0, detail);
            player.attach(1, detail);
            controls.decks[1].pitch = 23;
            access(&pipes[0], |q| q.len = 3_700);
            access(&pipes[1], |q| q.len = 64);
            assert_eq!(player.prioritize(&mut |f| f(&mut controls)), None);
            assert_eq!(player.next, 1, "the deck with 1 ms left wins");
            access(&pipes[1], |q| q.len = 4_096);
            for i in 0..2 {
                assert_eq!(player.prioritize(&mut |f| f(&mut controls)), Some(i));
                assert!(
                    player
                        .pump(&mut volume, &mut |f| f(&mut controls))
                        .await
                        .expect("visible sector")
                );
            }
            for pipe in &pipes {
                access(pipe, |q| assert!(q.trace.detail.ready()));
            }
            assert_eq!(access(&pipes[0], |q| q.len), 3_700);
            assert_eq!(access(&pipes[1], |q| q.len), 4_096);
            // The other deck's visible shortage wins over a speculative
            // refill on A.
            access(&pipes[1], |q| {
                q.trace.detail.head = 150;
                assert_eq!(q.source_tag()[1], b'~');
            });
            assert_eq!(player.prioritize(&mut |f| f(&mut controls)), Some(1));
            access(&pipes[1], |q| q.trace.detail.head = 0);

            // Both windows now have over three seconds ahead. A second
            // speculative read can wait for both decks to reach 200 ms.
            for pipe in &pipes {
                access(pipe, |q| q.len = 9_000);
            }
            assert_eq!(player.prioritize(&mut |f| f(&mut controls)), None);
            access(&pipes[1], |q| q.len = 9_100);
            assert_eq!(player.prioritize(&mut |f| f(&mut controls)), Some(0));
            controls.decks[1].jump(0);
            assert!(
                player.prioritize(&mut |f| f(&mut controls)).is_none(),
                "CUE takes priority"
            );

            // A saved cue is beyond every decoded packet. Service A's
            // visible shortage, then read the sector under B's requested
            // needle, even though B's decoder is still near the start.
            let target = 576_u32 * 588;
            controls.decks[1].jump(u64::from(target));
            // The fixture only contains analysis, so trying to decode
            // even one packet before servicing the cue would fail.
            player.next = 1;
            assert!(
                player
                    .pump(&mut volume, &mut |f| f(&mut controls))
                    .await
                    .expect("accept cue")
            );
            assert_eq!(controls.decks[1].usb_audio, State::Seeking);
            access(&pipes[0], |q| q.trace.detail.head = 150);
            for i in [0, 1] {
                assert_eq!(player.prioritize(&mut |f| f(&mut controls)), Some(i));
                assert!(
                    player
                        .pump(&mut volume, &mut |f| f(&mut controls))
                        .await
                        .expect("detail during seek")
                );
            }
            access(&pipes[0], |q| assert!(q.trace.detail.ready()));
            access(&pipes[1], |q| {
                assert!(q.consumed < target);
                assert_eq!(q.trace.detail.end, 768);
                assert_eq!(q.trace.detail.peak(576), Some(19));
            });
            controls.decks[1].jump(0);
            assert_eq!(player.prioritize(&mut |f| f(&mut controls)), None);
        });
    }

    #[test]
    fn live_trace_follows_source_samples_and_keeps_peaks_across_packet_edges() {
        let pipe = Mutex::new(RefCell::new(Queue::new()));
        let quiet = [[0; BLOCK]; 2];
        let mut impulse = quiet;
        for side in &mut impulse {
            side[42] = i32::MIN;
        }
        // Split a column at a packet boundary. The quiet tail cannot
        // erase an attack from the previous packet.
        publish(&impulse, 43, true, &pipe, 7, |_| 7);
        publish(&quiet, 981, true, &pipe, 8, |_| 7);
        let mut deck = Controls::new().decks[0];
        deck.usb = true;
        deck.usb_audio = State::Ready;
        deck.playing = true;
        access(&pipe, |q| {
            assert_eq!(q.trace.column(-1), 0);
            assert_eq!(q.trace.column(0), 255);
            assert_eq!(q.trace.column(1), 0);
            assert_eq!(q.trace.column(4), 0);
            let mut out = Window::SILENT;
            q.pull(deck, &mut out);
            assert_eq!(q.trace.head, 1);
            assert_eq!(q.trace.column(0), 255);
            for _ in 0..4 {
                q.pull(deck, &mut out);
            }
            assert_eq!(q.trace.column(-1), 255);
            let head = q.trace.head;
            deck.playing = false;
            q.pull(deck, &mut out);
            assert_eq!(q.trace.head, head);
            q.rewind();
            assert_eq!(q.trace.column(0), 0);
            assert_eq!(q.trace.overview[7], 255);
            q.reset();
            assert_eq!(q.trace.overview[7], 0);
        });
        // At wraparound, a quiet column must replace the old peak.
        publish(&impulse, 64, true, &pipe, 0, |_| 7);
        access(&pipe, |q| {
            q.trace.head = u32::try_from(LIVE_COLUMNS).expect("ring length") * LIVE_FRAMES / 64;
            q.consumed = q.trace.head * 64;
            q.len = 0;
        });
        publish(&quiet, 64, true, &pipe, 9, |_| 7);
        access(&pipe, |q| assert_eq!(q.trace.column(0), 0));
    }

    #[test]
    fn spectrum_separates_bands_and_never_confuses_height_with_hue() {
        for rate48 in [false, true] {
            let mut bass = wavegraph_media::waveform::Crossover::ZERO;
            let mut treble = bass;
            let alternating =
                core::array::from_fn::<_, 64, _>(|i| if i % 2 == 0 { i16::MAX } else { i16::MIN });
            for _ in 0..8 {
                hue(&mut bass, &[16_384; 64], rate48);
                hue(&mut treble, &alternating, rate48);
            }
            assert_eq!(hue(&mut bass, &[16_384; 64], rate48), 0);
            assert_eq!(hue(&mut treble, &alternating, rate48), 3);

            let mut trace = Trace::EMPTY;
            trace.rate48 = rate48;
            trace.record(0, 0, 31);
            trace.record(64, 0, (3 << 5) | 1);
            assert_eq!(trace.overview[0], 31);
            assert_eq!(trace.display_peak(0, 0), Some(31));
            trace.detail.append(&[0x4a; 256], 256);
            assert_eq!(trace.display_peak(0, 0), Some(10), "export height, PCM hue");
            assert_eq!(trace.display_peak(640, 1), Some(0xea), "unknown color");
        }
    }

    #[test]
    fn reversing_over_a_sector_keeps_the_export_grid_and_cached_heights() {
        for stride in [588_u32, 640] {
            let mut q = Queue::new();
            q.trace.rate48 = stride == 640;
            for _ in 0..4 {
                q.trace.detail.append(&[11; 256], 1600);
            }
            // The ring now covers rows 256..1024. Make live peaks
            // disagree with the export so even a one-frame swap fails.
            for bin in 255 * stride / LIVE_FRAMES..=406 * stride / LIVE_FRAMES {
                q.trace.record(bin * LIVE_FRAMES, 0, 29);
            }
            q.position(406 * stride);
            assert!(q.trace.detail.ready());
            assert_eq!(q.trace.peak(0), Some(11));
            q.position(405 * stride);
            assert!(!q.trace.detail.ready());
            assert_eq!(q.source_tag()[1], b'~');
            let window = q.trace.window();
            assert!(window.exported);
            assert_eq!(window.head, 405);
            assert_eq!(window.detail, (256, 1024, 1600));
            assert_eq!(q.trace.peak(-150), Some(29));
            assert_eq!(q.trace.peak(-149), Some(11));
            assert_eq!(q.trace.peak(0), Some(11));
            assert_eq!(q.trace.peak(149), Some(11));

            // A prepend near the end can leave the upper bound fixed.
            q.trace.detail.end = 700;
            let before = q.trace.window();
            q.trace.detail.first = 0;
            assert_ne!(q.trace.window(), before);
            assert!(q.trace.detail.ready());
            assert_eq!(q.trace.peak(0), Some(11));
        }
    }

    #[test]
    fn incomplete_export_extends_a_short_queue_only_where_rows_exist() {
        for rate48 in [false, true] {
            let mut q = Queue::new();
            q.trace.rate48 = rate48;
            let row = if rate48 { 640 } else { 588 };
            q.position(200 * row);
            q.trace.detail.append(&[31; 256], 800);
            assert!(!q.trace.detail.ready());
            q.trace.record(q.consumed, 1, 0);
            assert_eq!(q.trace.peak(0), Some(0), "decoded silence");
            assert_eq!(q.trace.peak(35), Some(31), "partial future");
            assert_eq!(q.trace.peak(90), None, "past the end of the sector");
            q.rewind();
            q.trace.detail.first = 256;
            q.trace.detail.end = 256;
            q.trace.detail.append(&[7; 256], 800);
            q.position(260 * row);
            assert!(!q.trace.detail.ready());
            assert_eq!(q.trace.peak(-10), None, "previous read is invalid");
            assert_eq!(q.trace.peak(10), Some(7));
        }
    }

    #[test]
    fn full_queue_leaves_visible_history_across_live_trace_wrap() {
        // Start on the last sample of a column to maximize the number
        // of bins needed for the queued samples and the visible history.
        let mut trace = Trace::EMPTY;
        let ring = u32::try_from(LIVE_COLUMNS).expect("ring length");
        let start = ring * LIVE_FRAMES - 1;
        trace.head = start / 64;
        let tail = start + u32::try_from(CAPACITY).expect("queue");
        let value = |bin: u32| u8::try_from(1 + bin % 251).expect("nonzero");
        for bin in 0..tail.div_ceil(LIVE_FRAMES) {
            trace.record(bin * LIVE_FRAMES, 0, value(bin));
        }
        let head = start / LIVE_FRAMES;
        for bin in head - (2 * 48_000_u32).div_ceil(LIVE_FRAMES)..tail.div_ceil(LIVE_FRAMES) {
            let offset = i32::try_from(bin).expect("bin") - i32::try_from(head).expect("head");
            assert_eq!(trace.column(offset), value(bin));
        }
        trace.head = tail.div_ceil(LIVE_FRAMES) * LIVE_FRAMES / 64;
        assert_eq!(trace.column(0), 0);
        assert_eq!(trace.column(-i32::try_from(ring).expect("ring") - 1), 0);
    }

    fn set_flac_rate(data: &mut [u8], hz: u32) {
        // STREAMINFO starts at byte 8. Its 20-bit rate begins ten bytes
        // later and shares the last byte with channel and precision bits
        // (RFC 9639, section 8.2). Preserve only that low nibble.
        let [_, hi, mid, lo] = (hz << 4).to_be_bytes();
        let flags = data[20] & 0x0f;
        data[18..21].copy_from_slice(&[hi, mid, lo | flags]);
        let info = wavegraph_flac::FlacStreamInfo::parse(&data[8..42]).expect("STREAMINFO");
        assert_eq!(info.sample_rate, hz);
    }

    // Two silent 4096-sample frames. Padding puts the first byte of
    // the second sync at offset 511. Its low byte is in another sector.
    fn silence(rate48: bool) -> Vec<u8> {
        let mut data = b"fLaC\0\0\0\x22".to_vec();
        data.extend([0x10, 0, 0x10, 0]);
        if rate48 {
            // 24-bit stereo with unknown encoded frame sizes.
            data.extend([0; 6]);
            data.extend([0x0b, 0xb8, 3, 0x70, 0, 0, 0x20, 0]);
        } else {
            data.extend([0, 0, 14, 0, 0, 14]);
            data.extend([0x0a, 0xc4, 0x42, 0xf0, 0, 0, 0x20, 0]);
        }
        data.extend([0; 16]);
        if rate48 {
            data.extend([0x81, 0, 1, 0xc1]);
            data.resize(495, 0);
            data.extend([
                0xff, 0xf8, 0xca, 0x1c, 0, 0x2b, 0, 0, 0, 0, 0, 0, 0, 0, 0xd6, 0x83,
            ]);
            data.extend([
                0xff, 0xf8, 0xca, 0x1c, 1, 0x2c, 0, 0, 0, 0, 0, 0, 0, 0, 0xa5, 0xb7,
            ]);
        } else {
            data.extend([0x81, 0, 1, 0xc3]);
            data.resize(497, 0);
            data.extend([
                0xff, 0xf8, 0xc9, 0x18, 0, 0xc2, 0, 0, 0, 0, 0, 0, 0xb8, 0xee,
            ]);
            data.extend([
                0xff, 0xf8, 0xc9, 0x18, 1, 0xc5, 0, 0, 0, 0, 0, 0, 0x2f, 0x9b,
            ]);
        }
        data
    }

    #[test]
    fn alternating_flac_readers_keep_their_own_lookahead() {
        let a = silence(false);
        let b = silence(true);
        let files = [("A       FLA", &a), ("B       FLA", &b)].map(|(short, data)| FileSpec {
            short,
            name: "",
            long: false,
            data,
        });
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let mut files = [
                volume.open_file("A.FLA").await.expect("A"),
                volume.open_file("B.FLA").await.expect("B"),
            ];
            let mut streams = [None, None];
            let mut marks = [None, None];
            let mut codec = decoder();
            let mut packet = [0; LIMIT + 2];
            let mut pcm = [[1; BLOCK]; 2];
            for pass in 0..3 {
                for (index, file) in files.iter_mut().enumerate() {
                    packet.fill(0xaa);
                    let frame = read_frame(
                        &mut volume,
                        file,
                        &mut packet,
                        &mut codec,
                        &mut streams[index],
                        &mut None,
                        &mut pcm,
                        false,
                    )
                    .await
                    .expect("read");
                    let stream = streams[index].as_ref().expect("FLAC");
                    assert_eq!(stream.rate48, index == 1);
                    if pass < 2 {
                        assert!(matches!(frame, Outcome::Frame(4096)));
                        assert!(pcm.iter().all(|p| p[..4096].iter().all(|s| *s == 0)));
                        if pass == 0 {
                            marks[index] = Some(stream.bookmark(*file));
                        }
                    } else {
                        assert!(matches!(frame, Outcome::End));
                    }
                }
            }
            // Reopen at the sync word split across sectors, discarding
            // the lookahead from EOF. Both rates must yield one block.
            for (stream, mark) in streams.iter_mut().zip(marks) {
                let (mut file, skip) = mark.expect("second packet");
                assert_eq!(file.position() + u64::from(skip), 511);
                let stream = stream.as_mut().expect("FLAC");
                stream.restore(file, skip, 8192, 4096);
                assert!(matches!(
                    stream
                        .next(&mut volume, &mut file, &mut packet, &mut pcm)
                        .await,
                    Ok(Outcome::Frame(4096))
                ));
                assert_eq!(stream.remaining, Some(0));
            }
        });
    }

    #[test]
    fn partial_flac_block_and_fastest_48k_window() {
        let pipe = Mutex::new(RefCell::new(Queue::new()));
        let mut pcm = [[i32::MAX; BLOCK]; 2];
        pcm[0][0] = i32::MIN;
        pcm[1][0] = i32::MIN;
        publish(&pcm, 157, true, &pipe, 0, |_| 7);
        let mut d = Controls::new().decks[0];
        d.usb = true;
        d.usb_audio = State::Ready;
        d.playing = true;
        d.pitch = 80;
        d.bend = 40;
        let mut out = Window::SILENT;
        access(&pipe, |q| {
            assert_eq!(q.len, 157);
            assert_eq!(q.pcm[0], [i16::MIN; 2]);
            assert_eq!(q.pcm[156], [i16::MAX; 2]);
            q.trace.rate48 = true;
            q.phase = 65535;
            q.consumed = 47999;
            q.pull(d, &mut out);
        });
        assert_eq!(out.step, 79859);
        assert_eq!(out.seconds, 1);
        let mut samples = [[wavegraph_core::sample::I24::default(); 2]; OUTPUT_FRAMES];
        out.render(&mut samples);
        assert!(samples[127][0].inner() > 0);
    }

    #[test]
    fn pause_wrap_starvation_and_last_right_tap() {
        let mut d = Controls::new().decks[0];
        d.usb = true;
        d.usb_audio = State::Ready;
        d.pitch = 80;
        d.bend = 40;
        let mut queue = Queue::new();
        let mut out = Window::SILENT;
        queue.first = CAPACITY - 17;
        queue.phase = 65535;
        queue.append(&[[i16::MIN; 2]; 144]);
        queue.pull(d, &mut out);
        assert!(!out.active() && !out.starved);
        d.playing = true;
        queue.pull(d, &mut out);
        assert!(out.starved && !out.active());
        assert_eq!((queue.len, queue.consumed, queue.phase), (144, 0, 65535));

        // The 145th sample completes one interpolation window. Wait
        // for a full lead until EOF confirms this is the final window.
        queue.append(&[[i16::MIN; 2]]);
        queue.pull(d, &mut out);
        assert!(out.starved && !out.active());
        queue.eof = true;
        queue.pull(d, &mut out);
        assert!(!out.starved && out.active());
        let mut samples = [[wavegraph_core::sample::I24::default(); 2]; OUTPUT_FRAMES];
        out.render(&mut samples);
        assert!(samples.as_flattened().iter().all(|s| s.inner() == -8388608));
        assert_eq!(queue.consumed, 144);
        assert_eq!(queue.len, 1);

        queue.pull(d, &mut out);
        out.render(&mut samples);
        assert!(samples[0][0].inner() < 0);
        assert!(samples[1..].as_flattened().iter().all(|s| s.inner() == 0));
        assert_eq!(queue.len, 0);
        assert!(!out.starved);
    }

    #[test]
    fn a_starved_deck_resumes_at_the_exact_window_while_its_neighbor_plays() {
        let mut deck = Controls::new().decks[0];
        deck.usb = true;
        deck.usb_audio = State::Ready;
        deck.playing = true;
        let source: [[i16; 2]; 3 * PREROLL] =
            core::array::from_fn(|i| [i16::try_from(i).expect("ramp"); 2]);
        let mut a = Queue::new();
        let mut b = Queue::new();
        a.first = CAPACITY - 17;
        a.append(&source[..PREROLL]);
        b.append(&source);

        // Both decks play identical ramps until A runs short. B's first
        // extra block gives the exact next phase and samples for A.
        let [mut left, mut right] = [Window::SILENT; 2];
        for _ in 0..32 {
            a.pull(deck, &mut left);
            b.pull(deck, &mut right);
            assert!(right.active());
            if left.starved {
                break;
            }
            // At the last available block only B has a full right
            // guard. Compare all central tap pairs up to the actual
            // last audible position for this constant speed.
            let last = (left.phase + 127 * left.step) >> 16;
            let body = GUARD..GUARD + usize::try_from(last).expect("last index") + 2;
            assert_eq!(left.pcm[body.clone()], right.pcm[body]);
        }
        assert!(left.starved && !left.active());
        let next = right;
        let after = b.consumed;
        let position = |q: &Queue| {
            (
                q.first,
                q.consumed,
                q.phase,
                q.trace.head,
                q.trace.detail.head,
            )
        };
        let stopped = position(&a);

        // An incomplete refill must leave the timeline frozen. B can
        // keep consuming its own cached audio with no USB activity.
        let last = PREROLL + (PREROLL - a.len) - 1;
        a.append(&source[PREROLL..last]);
        assert_eq!(a.len, PREROLL - 1);
        for _ in 0..8 {
            a.pull(deck, &mut left);
            b.pull(deck, &mut right);
            assert!(left.starved && !left.active());
            assert_eq!(position(&a), stopped);
            assert!(right.active() && !right.starved);
        }
        assert!(b.consumed > after);
        a.append(&source[last..=last]);
        a.pull(deck, &mut left);
        assert!(left.active() && !left.starved);
        // Unused guard cells may still hold older ring data. Check
        // exactly what CPU1 hears when A resumes at the saved phase.
        assert_eq!((left.phase, left.step), (next.phase, next.step));
        let mut resumed = [[wavegraph_core::sample::I24::default(); 2]; OUTPUT_FRAMES];
        let mut reference = resumed;
        left.render(&mut resumed);
        next.render(&mut reference);
        assert_eq!(resumed, reference);
        assert_eq!(a.consumed, after);

        // Requiring the threshold for every pull would immediately
        // stall again as soon as the resumed block left the queue.
        a.pull(deck, &mut left);
        assert!(left.active() && !left.starved);
    }

    #[test]
    fn hard_panned_mp3_planes_survive_both_decks_and_meter_independently() {
        use crate::audio::{Block, Mixer, Storage};
        use wavegraph_fm1_core::{AudioBlock, Render};

        // Each MP3 output plane contains normalized float bit patterns.
        // Drive one side beyond full scale. Quantization must saturate
        // that channel without feeding its partner or swapping B's sides.
        let pipe = Mutex::new(RefCell::new(Queue::new()));
        let mut mixer = Mixer::new(Box::leak(Box::new(Storage::new())));
        for (deck, side) in [(0, 0), (1, 1), (0, 1), (1, 0)] {
            let mut pcm = [[0; BLOCK]; 2];
            pcm[side].fill(1.5_f32.to_bits().cast_signed());
            access(&pipe, Queue::reset);
            publish(&pcm, FRAME, false, &pipe, 0, |_| 7);
            let mut block = Block::new();
            // The other strip is an empty USB deck. Host builds can also
            // play the demo bank, whose release ramp belongs to another test.
            for setting in &mut block.settings {
                setting.usb = true;
            }
            block.settings[deck].usb_audio = State::Ready;
            block.settings[deck].playing = true;
            block.settings[deck].cue = u8::try_from(side + 1).expect("side");
            access(&pipe, |q| {
                assert_eq!(q.pcm[0][side], i16::MAX);
                assert_eq!(q.pcm[0][side ^ 1], 0);
                q.pull(block.settings[deck], &mut block.usb[deck]);
            });
            mixer.render(0, &mut block);
            let mut output = [[0; 2]; OUTPUT_FRAMES];
            block.write(&mut output);
            assert!(
                output.iter().all(|frame| frame[side ^ 1] == 0),
                "deck {deck}, side {side}: {:?}",
                output.iter().find(|frame| frame[side ^ 1] != 0)
            );
            assert!(output[127][side] > 0);
            assert!(block.status.levels[deck][side] > 0);
            assert_eq!(block.status.levels[deck][side ^ 1], 0);
        }
    }

    #[test]
    fn decoded_strip_reaches_mixer_and_stalls_count_separately() {
        use crate::audio::{Block, Mixer, Storage};
        use wavegraph_fm1_core::{AudioBlock, Render};

        // A constant full-scale test vector exposes wrap on conversion.
        // Clamp each channel, then pass both through the
        // same gain ramp and output block used by the hardware.
        let pipe = Mutex::new(RefCell::new(Queue::new()));
        let pcm = [[1.0_f32.to_bits().cast_signed(); BLOCK]; 2];
        publish(&pcm, FRAME, false, &pipe, 0, |_| 7);
        let mut mixer = Mixer::new(Box::leak(Box::new(Storage::new())));
        let mut block = Block::new();
        block.settings[0].usb = true;
        block.settings[0].usb_audio = State::Ready;
        block.settings[0].playing = true;
        access(&pipe, |q| q.pull(block.settings[0], &mut block.usb[0]));
        mixer.render(0, &mut block);
        let mut output = [[0; 2]; OUTPUT_FRAMES];
        block.write(&mut output);
        let [left, right] = output[OUTPUT_FRAMES - 1];
        assert_eq!(left, right);
        assert!(right > 0);
        assert_eq!(block.status.starvation, 0);

        access(&pipe, Queue::reset);
        access(&pipe, |q| q.pull(block.settings[0], &mut block.usb[0]));
        mixer.render(128, &mut block);
        assert_eq!(block.status.starvation, 1);
        assert_eq!(block.status.xruns, 0);
    }

    #[test]
    fn independent_fat_cursors_prime_rewind_drain_and_reject_bad_input() {
        // A Layer III frame with zero granule lengths decodes to silence.
        // Cross multiple sectors, a padding change, and a bitrate change.
        let mut data = b"ID3\x04\0\0\0\0\0\x02\0\0".to_vec();
        for (byte, len) in [(0x90, 417), (0x92, 418), (0xa0, 522)] {
            let at = data.len();
            data.resize(at + len, 0);
            data[at..at + 4].copy_from_slice(&[0xff, 0xfb, byte, 0]);
        }
        let good = silence(false);
        let mut bad_crc = good.clone();
        bad_crc[509] ^= 1;
        let mut too_big = good.clone();
        too_big[10] = 0x20;
        let mut too_slow = good.clone();
        set_flac_rate(&mut too_slow, 32_000);
        let mut fast = vec![0; 384 * 3];
        for packet in fast.as_chunks_mut::<384>().0 {
            packet[..4].copy_from_slice(&[0xff, 0xfb, 0x94, 0]);
        }

        // Same 8192 silent samples at 96 kHz. Update STREAMINFO, the
        // frame rate codes, and the corresponding CRC8 and CRC16 pairs.
        let mut high = good.clone();
        set_flac_rate(&mut high, 96_000);
        for (at, header, crc) in [(497, 0x14, 0xa3a6_u16), (511, 0x13, 0x34d3)] {
            high[at + 2] = 0xcb;
            high[at + 5] = header;
            high[at + 12..at + 14].copy_from_slice(&crc.to_be_bytes());
        }

        // One 24-bit stereo frame at 96 kHz. COMM precedes SSND so
        // the player can reject it before reading the sound chunk.
        let mut aiff = b"FORM\0\0\0\x34AIFF".to_vec();
        aiff.extend(b"COMM\0\0\0\x12");
        aiff.extend([0, 2, 0, 0, 0, 1, 0, 24]);
        aiff.extend([0x40, 15, 0xbb, 0x80, 0, 0, 0, 0, 0, 0]);
        aiff.extend(b"SSND\0\0\0\x0e");
        aiff.extend([0; 14]);

        let files = [
            FileSpec {
                short: "STEREO  AAC",
                name: "",
                long: false,
                data: aac::FIXTURE,
            },
            FileSpec {
                short: "VALID   FLA",
                name: "",
                long: false,
                data: &good,
            },
            FileSpec {
                short: "CRC     FLA",
                name: "",
                long: false,
                data: &bad_crc,
            },
            FileSpec {
                short: "BLOCK   FLA",
                name: "",
                long: false,
                data: &too_big,
            },
            FileSpec {
                short: "RATE    FLA",
                name: "",
                long: false,
                data: &too_slow,
            },
            FileSpec {
                short: "FAST    MP3",
                name: "",
                long: false,
                data: &fast,
            },
            FileSpec {
                short: "HIGH    FLA",
                name: "",
                long: false,
                data: &high,
            },
            FileSpec {
                short: "HIGH    AIF",
                name: "",
                long: false,
                data: &aiff,
            },
            FileSpec {
                short: "TRACK   MP3",
                name: "",
                long: false,
                data: &data,
            },
            FileSpec {
                short: "BAD     MP3",
                name: "",
                long: false,
                data: b"RIFF1234WAVE",
            },
            FileSpec {
                short: "LOSSLESSMP3",
                name: "",
                long: false,
                data: b"fLaC",
            },
            FileSpec {
                short: "RATE    MP3",
                name: "",
                long: false,
                data: &[0xff, 0xfb, 0x98, 0],
            },
            FileSpec {
                short: "MONO    MP3",
                name: "",
                long: false,
                data: &[0xff, 0xfb, 0x90, 0xc0],
            },
            FileSpec {
                short: "SHORT   MP3",
                name: "",
                long: false,
                data: &data[..30],
            },
        ];
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let file = volume.open_file("TRACK.MP3").await.expect("track");
            let mut a = decoder();
            let mut b = decoder();
            let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
            let [mut first, mut second] = [const { Estimate::EMPTY }; 2];
            let mut player = Player {
                readers: [
                    Reader::new(&mut a, &pipes[0], &mut first),
                    Reader::new(&mut b, &pipes[1], &mut second),
                ],
                pcm: &mut [[1; BLOCK]; 2],
                packet: &mut [0; LIMIT + 2],
                next: 0,
            };
            let mut controls = Controls::new();
            for i in 0..2 {
                assert!(controls.load_usb(i));
                player.install(i, file, controls.decks[i].cue, [true; 2]);
            }
            for _ in 0..8 {
                player
                    .pump(&mut volume, &mut |f| f(&mut controls))
                    .await
                    .expect("prime");
            }
            for (pipe, deck) in pipes.iter().zip(&controls.decks) {
                assert_eq!(deck.usb_audio, State::Ready);
                access(pipe, |q| {
                    assert!(q.eof);
                    assert_eq!(q.len, 3 * FRAME);
                    assert!(q.pcm[..q.len].iter().all(|s| *s == [0; 2]));
                });
            }

            controls.decks[0].playing = true;
            let mut out = Window::SILENT;
            for _ in 0..28 {
                access(&pipes[0], |q| q.pull(controls.decks[0], &mut out));
            }
            player
                .pump(&mut volume, &mut |f| f(&mut controls))
                .await
                .expect("end");
            assert!(!controls.decks[0].playing);
            assert_eq!(controls.decks[0].usb_audio, State::Seeking);
            player
                .pump(&mut volume, &mut |f| f(&mut controls))
                .await
                .expect("rewind");
            // This entire short song is still in the history. Rewind
            // restores all three packets without another decoder turn.
            assert_eq!(controls.decks[0].usb_audio, State::Ready);
            assert_eq!(access(&pipes[0], |q| (q.consumed, q.len)), (0, 3 * FRAME));
            assert_eq!(access(&pipes[1], |q| q.len), 3 * FRAME);

            controls.decks[1].playing = true;
            let flac = volume.open_file("VALID.FLA").await.expect("FLAC");
            assert!(controls.load_usb(0));
            access(&pipes[0], |q| q.trace.overview[12] = 255);
            player.install(0, flac, controls.decks[0].cue, [true; 2]);
            assert_eq!(access(&pipes[0], |q| q.trace.overview[12]), 0);
            for _ in 0..2 {
                player
                    .pump(&mut volume, &mut |f| f(&mut controls))
                    .await
                    .expect("FLAC beside MP3");
            }
            assert_eq!(controls.decks[0].usb_audio, State::Ready);
            assert_eq!(access(&pipes[0], |q| q.len), 8192);
            assert_eq!(access(&pipes[0], |q| q.trace.frames), 8192);
            access(&pipes[0], |q| {
                assert_eq!(q.trace.cursor(), 0);
                q.trace.head = 4096 / 64;
                assert_eq!(q.trace.cursor(), 117);
            });
            assert_eq!(access(&pipes[1], |q| q.len), 3 * FRAME);
            for (name, state) in [
                ("CRC.FLA", State::Failed),
                ("BLOCK.FLA", State::Unsupported(Format::Block)),
                ("RATE.FLA", State::Unsupported(Format::Rate(32_000))),
                ("HIGH.FLA", State::Unsupported(Format::Rate(96_000))),
                ("HIGH.AIF", State::Unsupported(Format::Rate(96_000))),
                ("BAD.MP3", State::Failed),
                ("LOSSLESS.MP3", State::Failed),
                ("RATE.MP3", State::Unsupported(Format::Rate(32_000))),
                ("MONO.MP3", State::Unsupported(Format::Channels)),
                ("SHORT.MP3", State::Failed),
            ] {
                let bad = volume.open_file(name).await.expect("fixture");
                assert!(controls.load_usb(0));
                player.install(0, bad, controls.decks[0].cue, [true; 2]);
                player
                    .pump(&mut volume, &mut |f| f(&mut controls))
                    .await
                    .expect("handle bad stream");
                assert_eq!(controls.decks[0].usb_audio, state);
                assert!(controls.decks[1].playing);
                assert_eq!(access(&pipes[0], |q| q.len), 0);
                assert_eq!(access(&pipes[1], |q| q.len), 3 * FRAME);
            }
            for (name, rate48, frames) in [
                ("FAST.MP3", true, 3456),
                ("STEREO.AAC", false, 6144),
                ("TRACK.MP3", false, 3456),
                ("FAST.MP3", true, 3456),
                ("VALID.FLA", false, 8192),
            ] {
                assert!(controls.load_usb(0));
                let file = volume.open_file(name).await.expect("clock");
                player.install(0, file, controls.decks[0].cue, [false; 2]);
                assert_eq!(player.cue_clock(0), None, "no inherited sample rate");
                for _ in 0..8 {
                    player
                        .pump(&mut volume, &mut |f| f(&mut controls))
                        .await
                        .expect("decode");
                }
                assert_eq!(controls.decks[0].usb_audio, State::Ready);
                let rate = if rate48 { 48_000 } else { 44_100 };
                assert_eq!(
                    player.cue_clock(0),
                    Some((rate, u32::try_from(frames).expect("clip")))
                );
                access(&pipes[0], |q| {
                    let tag = if name.ends_with(".FLA") {
                        b"F-"
                    } else if name.ends_with(".AAC") {
                        b"A-"
                    } else {
                        b"M-"
                    };
                    assert_eq!(&q.source_tag(), tag);
                    assert_eq!(q.trace.rate48, rate48);
                    assert_eq!(q.len, frames);
                    assert_eq!(q.producer(), q.trace.frames);
                });
            }
            controls.clear_usb();
            player.clear();
            assert!(player.readers.iter().all(|r| r.start.is_none()));
            assert!(pipes.iter().all(|pipe| access(pipe, |q| q.len) == 0));
        });
    }
}
