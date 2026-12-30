//! Each stereo strip has independent left and right filter histories.
//! Both players apply three bands of EQ ahead of each filter. Both sides share
//! a fader and send their center signal to one room per strip. Independent
//! Beat FX follow both faders. Master mode reuses A's unit after summing
//! the dry strips, retiring both strip returns.
//! Built-in records track the DAC timeline.
//! USB strips advance only when CPU0 supplied a fresh PCM window.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Q23 audio, Q7 levels and bounded per-block increments. Record positions wrap explicitly."
)]

use crate::{
    Status,
    controls::{Beat, BeatFx, BeatRack, Channel, Controls, Route, Settings},
    tracks,
};
use wavegraph_core::{Event, Process, ProcessContext, sample::I24};
use wavegraph_fm1_core::{AudioBlock, OUTPUT_FRAMES, OutputBlock, Render};
use wavegraph_fx::{
    Delay, DjFilter, Flanger, FlangerControls, Message, REVERB_SAMPLES, Slicer, SlicerControls,
};
use wavegraph_fx::{EqControls, ThreeBandEq};
use wavegraph_lfo::PhaseControl;

mod master;
use master::MasterDrive;

const RATE: u32 = 44118;
type Mono = [I24; OUTPUT_FRAMES];
type Stereo = [[I24; 2]; OUTPUT_FRAMES];

#[cfg(feature = "browser")]
type Room = wavegraph_fx::PackedReverb<'static>;
#[cfg(not(feature = "browser"))]
type Room = wavegraph_fx::Reverb<'static>;
#[cfg(feature = "browser")]
type RoomSample = [u8; 3];
#[cfg(not(feature = "browser"))]
type RoomSample = i32;
#[cfg(feature = "browser")]
const EMPTY_ROOM: RoomSample = [0; 3];
#[cfg(not(feature = "browser"))]
const EMPTY_ROOM: RoomSample = 0;

/// CPU0 writes settings before handing the block to CPU1. The matching
/// position, VU peaks, and audio travel back in the same owned block.
pub(crate) struct Block {
    pub settings: [Settings; 2],
    pub fx: BeatRack,
    pub drive_db: u8,
    pub status: Status,
    #[cfg(feature = "browser")]
    pub intro: crate::startup::Intro,
    #[cfg(feature = "browser")]
    pub usb: [crate::stream::Window; 2],
    #[cfg(feature = "browser")]
    pub(crate) analysis: crate::key_lock::Input,
    pcm: OutputBlock,
}

impl Block {
    pub const fn new() -> Self {
        Self {
            settings: Controls::new().decks,
            #[cfg(feature = "browser")]
            analysis: crate::key_lock::Input::new(),
            fx: BeatRack::new(),
            drive_db: 0,
            #[cfg(feature = "browser")]
            intro: if cfg!(target_os = "none") {
                crate::startup::Intro::Pending
            } else {
                crate::startup::Intro::Skip
            },
            status: Status {
                #[cfg(feature = "led-lab")]
                lab: crate::led_lab::Report::IDLE,
                rows: [0; 2],
                intervals: [None; 3],
                fx_steps: [None; 3],
                levels: [[0; 2]; 2],
                reduction_db: 0,
                xruns: 0,
                misses: [0; 2],
                render_us: 0,
                fps: 0,
                #[cfg(feature = "browser")]
                positions: [0; 2],
                #[cfg(feature = "browser")]
                revisions: [0; 2],
                #[cfg(feature = "browser")]
                link: crate::radio::LinkState::Off,
                #[cfg(feature = "browser")]
                peer: None,
                ticks: 0,
                #[cfg(feature = "browser")]
                rx: 0,
                #[cfg(feature = "browser")]
                gaps: 0,
                #[cfg(feature = "browser")]
                tx: 0,
                #[cfg(feature = "browser")]
                midi: [[0; 3]; 3],
                #[cfg(feature = "browser")]
                packet_aes: crate::radio::PacketAes::Unknown,
                #[cfg(feature = "browser")]
                key_fault: false,
                #[cfg(feature = "browser")]
                locked: [false; 2],
                #[cfg(feature = "browser")]
                lock_us: [0; 4],
                #[cfg(feature = "browser")]
                splash: None,
                #[cfg(feature = "browser")]
                usb_fault: [0; 32],
                #[cfg(feature = "browser")]
                starvation: 0,
                #[cfg(feature = "browser")]
                buffer_ms: [0; 2],
                #[cfg(feature = "browser")]
                supply_ms: [[0; 2]; 2],
                #[cfg(feature = "browser")]
                trial_ms: None,
                #[cfg(feature = "browser")]
                sources: [[0; 2]; 2],
                #[cfg(feature = "browser")]
                elapsed: [0; 2],
            },
            #[cfg(feature = "browser")]
            usb: [crate::stream::Window::SILENT; 2],
            pcm: [[0; 2]; OUTPUT_FRAMES],
        }
    }
}
impl AudioBlock for Block {
    fn write(&self, out: &mut OutputBlock) {
        out.copy_from_slice(&self.pcm);
    }
}

// Spiral's diffusion reads at 263 and 421 DAC frames. Keep those
// reflections in PCM16. Both longer histories store logarithmic bytes
// and need one additional group for interpolation between group centers.
const NATIVE: usize = 421;
const LINE_BYTES: usize = 9666;
// Four beats at 90 BPM span 240 * 24000000 / (90 * 544) DAC frames.
// Round up to whole groups of 16. The remaining bytes give 1469
// four-frame intervals, enough for a quarter beat at 113 BPM.
const LONG: usize = 7354;
const MID: usize = LINE_BYTES - 2 * NATIVE - LONG;
const HISTORY: u64 = (LONG as u64 - 1) * 16;
const _: () = assert!(HISTORY * 90 * 544 >= 240 * 24_000_000);

struct BeatLine {
    echo: [i16; NATIVE],
    mid: [u8; MID],
    long: [u8; LONG],
}

impl BeatLine {
    const fn new() -> Self {
        Self {
            echo: [0; NATIVE],
            mid: [0; MID],
            long: [0; LONG],
        }
    }

    fn unit(&'static mut self) -> BeatUnit {
        let echo = Delay::with_rate(&mut self.echo, fm1_audio::FRAME_RATE)
            .expect("native line")
            .with_long_taps(&mut self.mid, &mut self.long)
            .expect("four beats at 90 BPM");
        BeatUnit::new(echo)
    }
}

const _: () = assert!(size_of::<[BeatLine; 2]>() == 19_332);

/// Pick a musical subdivision before rounding the delay to whole frames.
/// A fixed clamp at the end of the line would drift off the beat. The
/// caller retains the requested detent so the longer tap can return.
fn delay_tap(speed: u64, requested: u8) -> (u8, u64) {
    // At 1/8 beat the Q32 numerator is 2^29. Each detent doubles it.
    // Compare before dividing to do just one division on the audio core.
    let mut division = requested.min(5);
    let mut period = 1_u64 << (29 + division);
    let capacity = HISTORY.saturating_mul(speed);
    while division > 0 && period > capacity {
        division -= 1;
        period >>= 1;
    }
    (division, (period + speed / 2) / speed.max(1))
}

pub(crate) struct Storage {
    #[cfg(feature = "browser")]
    keys: crate::key_lock::Buffers,
    lines: [BeatLine; 2],
    rooms: [[RoomSample; REVERB_SAMPLES]; 2],
}
impl Storage {
    pub const fn new() -> Self {
        Self {
            #[cfg(feature = "browser")]
            keys: crate::key_lock::Buffers::new(),
            lines: [const { BeatLine::new() }; 2],
            rooms: [[EMPTY_ROOM; REVERB_SAMPLES]; 2],
        }
    }
}

struct Deck {
    position: u64,
    #[cfg(feature = "browser")]
    platter: Platter,
    last_step: i64,
    cue: u8,
    gain: i32,
    last: [I24; 2],
    eq: [ThreeBandEq; 2],
    filter: [DjFilter<RATE>; 2],
    cutoff: i8,
    room: Room,
    room_gain: i32,
    peaks: [u8; 2],
}

/// A job starts at a Q32 beat position. The signed mean velocity
/// includes wheel motion, while the motor alone sets delay spacing.
#[derive(Clone, Copy, Default)]
struct Clock {
    start: u64,
    delta: i64,
    motor: i64,
}

impl Clock {
    /// Use the phase of the first sample in the accepted block. Pausing
    /// removes the cursor so even the step directly under it can be edited.
    fn key(self, division: u8) -> Option<u8> {
        if self.delta == 0 {
            return None;
        }
        Some(BeatFx::step_at(self.phase(division).phase?, division))
    }

    /// A period is 2^division / 8 beats. Divide Q32 beat position and
    /// signed travel by that period to get turns and turns per frame.
    fn phase(self, division: u8) -> PhaseControl {
        // Only the fractional turn survives. Shift the signed velocity
        // before wrapping so a backspin follows the same grid in reverse.
        let fraction = |q32: u64| u32::try_from(q32 & u64::from(u32::MAX)).expect("low word");
        PhaseControl {
            increment: fraction(((self.delta * 8) >> division).cast_unsigned()),
            phase: Some(fraction(self.start.wrapping_mul(8) >> division)),
        }
    }
}

struct BeatUnit {
    previous: BeatFx,
    /// Target on the last audible block, held through pause and scratch.
    interval: Option<u8>,
    echo: Delay<'static>,
    echo_gain: i32,
    flange: Flanger,
    gate: Slicer,
}

/// Wheel position arrives in quarter ticks. Keep the unplayed distance
/// in Q32 beats and the associated time in DAC frames. A delayed packet
/// can change our speed estimate but must never change the final cue.
#[cfg(feature = "browser")]
pub(crate) struct Platter {
    read: i32,
    stamp: Option<u16>,
    age: u16,
    pending: i64,
    frames: u16,
    previous: i64,
    residue: i64,
    motor: i64,
}

#[cfg(feature = "browser")]
impl Platter {
    pub(crate) const fn new() -> Self {
        Self {
            read: 0,
            stamp: None,
            age: 0,
            pending: 0,
            frames: 0,
            previous: 0,
            residue: 0,
            motor: 0,
        }
    }

    pub(crate) fn motion(&mut self, s: Settings) -> i64 {
        // A 33 1/3 rpm turn takes 9/5 seconds or (9/5)*(128/60)
        // beats. The surface reports 248 top ticks per turn.
        const DEN: i64 = 5 * 60 * 248 * 4;
        const DISTANCE: i64 = ((1_i64 << 32) * 9 * 128 + DEN / 2) / DEN;
        const N: u16 = 128;
        const _: () = assert!(OUTPUT_FRAMES == 128);

        // Use the DAC clock for repeated or missing timestamps. Ignore
        // stale sender time after a pause, a new touch, or a lost link.
        self.age = self.age.saturating_add(N);
        if s.jog_ms.is_none() || self.age > 12 * N {
            self.stamp = None;
        }
        let ticks = s.jog.wrapping_sub(self.read);
        if ticks != 0 {
            let elapsed = s
                .jog_ms
                .zip(self.stamp)
                .map(|(now, was)| now.wrapping_sub(was) & 8191);
            let span = match elapsed {
                // 24 MHz / 544 clocks per frame gives 750/17 frames
                // per ms. Half the denominator rounds to nearest.
                Some(ms @ 1..=32) => (ms * 750 + 8) / 17,
                None => 2 * N,
                _ => self.age.max(2 * N),
            };
            self.stamp = s.jog_ms;
            self.read = s.jog;
            self.age = 0;

            // Keep fractional-block time across reports, but do not
            // accumulate more than two blocks of scheduling jitter.
            self.frames = self.frames.min(2 * N) + span.max(N);
            self.pending = self.pending.saturating_add(i64::from(ticks) * DISTANCE);
        }
        if self.frames == 0 {
            return 0;
        }

        // Divide before multiplying to keep the product bounded. Spend
        // the remainder on the final block so a round trip is exact.
        let distance = if self.frames <= N {
            self.pending
        } else {
            (self.pending / i64::from(self.frames)) * i64::from(N)
        };
        self.frames = self.frames.saturating_sub(N);
        self.pending -= distance;
        distance
    }
}

/// USB clocks have separate motion and repeat spacing. Signed hand
/// travel moves the modulation phase, while scratching and buffering
/// leave the last delay tap in place. The result is (Q32 beats per DAC
/// frame, signed Q32 beats advanced by this block).
// Run the clock conversion once per block from flash to leave the
// SRAM-resident worker room for the per-sample strip processing.
#[cfg(feature = "browser")]
#[inline(never)]
fn usb_motion(s: &Settings, active: bool, stroke: Option<(i32, bool)>) -> (i64, i64) {
    if !active {
        return (0, 0);
    }
    // Below 3 BPM even the shortest detent cannot reliably fit.
    // Treat implausible metadata like an unknown tempo on the FX bus.
    let (source, tempo) = match s.fx_tempo() {
        (_, ..300_000) => (12_800, 12_800 * i64::from(s.motor_rate())),
        pair => pair,
    };
    let motor = if s.playing && !s.hold && s.scrub == 0 {
        // tempo / 100000 gives BPM. Multiply by ticks / (60 * hz)
        // for beats per frame and by 2^32 for the phase accumulator.
        // Cancel 2^16 from numerator and denominator before multiplying
        // so even 999.99 BPM at 112% stays below 4.0e15.
        const DEN: i64 = fm1_audio::FRAME_RATE.0 as i64 * 60 * 100_000;
        const _: () = assert!(DEN & 0xffff == 0);
        let den = DEN >> 16;
        let num = tempo * i64::from(fm1_audio::FRAME_RATE.1) * (1 << 16);
        (num + den / 2) / den
    } else {
        0
    };

    let travel = match stroke {
        Some((frames, rate48)) => {
            // The FIR window reports actual travel in Q16 source frames.
            // Convert to Q32 beats at the recording's own BPM. Cancelling
            // 16 from 65536 / (100 * 60) keeps even i32::MIN in range.
            let rate = if rate48 { 48_000 } else { 44_100 };
            i64::from(frames) * i64::from(source) * 4096 / (375 * rate)
        }
        None => motor * 128,
    };
    (motor, travel)
}

/// One Q32 turn per quarter note on the 128 BPM demo records.
/// Signed speed is in thousandths of the nominal playback rate.
/// Multiplying by 544/24000000 seconds per frame converts turns per
/// second to turns per frame. Round only once, before applying direction.
fn step(s: Settings) -> i64 {
    let speed = if s.scrub != 0 {
        1250 * i64::from(s.scrub)
    } else if s.playing {
        #[cfg(feature = "browser")]
        if s.hold {
            return 0;
        }
        i64::from(s.motor_rate())
    } else {
        return 0;
    };
    let (hz, ticks) = fm1_audio::FRAME_RATE;
    let den = 60 * 1000 * i64::from(hz);
    let num = (1_i64 << 32) * 128 * i64::from(ticks) * speed.abs();
    speed.signum() * ((num + den / 2) / den)
}

fn level(percent: u8) -> i32 {
    (i32::from(percent) * 128 + 50) / 100
}

/// One room, delay, or flanger can change the center of a stereo pair
/// while preserving its left-minus-right signal. Only the send is mono.
fn process_center(frames: &mut Stereo, effect: impl FnOnce(&mut Mono)) {
    // Q23 samples fit a signed 25-bit sum. Use the same rounding before
    // and after the effect so even a one-bit side difference survives.
    let mid = |[l, r]: [I24; 2]| (l.inner() + r.inner()) >> 1;
    let mut center = core::array::from_fn(|i| I24::new_unchecked(mid(frames[i])));
    effect(&mut center);

    // Adding the change M' - M to both channels preserves L - R exactly.
    // Intersect the two channels' available Q23 headroom so neither clips.
    for (frame, wet) in frames.iter_mut().zip(&center) {
        let [l, r] = *frame;
        let change = (wet.inner() - mid(*frame)).clamp(
            I24::MIN.inner() - l.min(r).inner(),
            I24::MAX.inner() - l.max(r).inner(),
        );
        *frame = frame.map(|x| I24::new_unchecked(x.inner() + change));
    }
}

/// The effect nodes return only wet audio. Ramp by 2/128 per frame,
/// so even a full-depth punch out is dry within half a block.
fn send(
    fx: &mut impl Process<Message, I24>,
    samples: &mut Mono,
    gain: &mut i32,
    target: i32,
    room: bool,
) {
    let mut wet = [I24::default(); OUTPUT_FRAMES];
    fx.process(&mut ProcessContext {
        frames: OUTPUT_FRAMES,
        inputs: &[samples],
        outputs: &mut [&mut wet],
        events: &[Event {
            frame: 0,
            port: 0,
            message: Message::Wet(128),
        }],
        emit: &mut Err,
    });
    for (sample, tail) in samples.iter_mut().zip(wet) {
        *gain += (target - *gain).clamp(-2, 2);
        *sample = if room {
            // Match the desktop rack's fourfold return trim for this small room.
            I24::from_pcm_i32(sample.inner() + ((tail.inner() * *gain) >> 7) * 4)
        } else {
            // At maximum depth mix equal parts dry and delayed. Even at
            // opposite full scales the difference times 128 fits in i32.
            let change = ((tail.inner() - sample.inner()) * *gain) >> 8;
            I24::new_unchecked(sample.inner() + change)
        };
    }
}

impl Deck {
    fn play_motor(&mut self, index: usize, motor: i64, samples: &mut Stereo) {
        for sample in samples {
            *sample = [tracks::sample(index, self.position); 2];
            self.position = self.position.wrapping_add_signed(motor);
        }
    }

    fn new(room: &'static mut [RoomSample; REVERB_SAMPLES]) -> Self {
        Self {
            position: 0,
            #[cfg(feature = "browser")]
            platter: Platter::new(),
            last_step: 0,
            cue: 0,
            gain: 0,
            last: [I24::SILENCE; 2],
            eq: [ThreeBandEq::new(RATE).expect("positive rate"); 2],
            filter: [DjFilter::default(); 2],
            cutoff: 0,
            room: Room::new(room),
            room_gain: 0,
            peaks: [0; 2],
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Filter values are within -64..=64."
    )]
    fn effects(&mut self, s: Settings, samples: &mut Stereo) {
        // The 250 Hz and 3.2 kHz crossovers follow the source even at
        // unity. A first knob move therefore starts from the current
        // bass and treble content. The EQ ramps edits over 64 samples
        // and preserves the exact Q23 input when all gains settle at 0 dB.
        for (side, eq) in self.eq.iter_mut().enumerate() {
            eq.set_controls(EqControls {
                db: s.eq,
                enabled: true,
            });
            for frame in &mut *samples {
                frame[side] = eq.tick(frame[side]);
            }
        }

        // Both surfaces share one cutoff. Changing which parameter a
        // physical knob controls must leave the signal feeding the room intact.
        // Map the knob's two 50-step halves to the filter's 64-step halves.
        let amount = s.insert_amount(Channel::Filter);
        let cutoff = (i16::from(amount) * 64 / 50) as i8;
        if self.cutoff != cutoff {
            for filter in &mut self.filter {
                filter.set(cutoff);
            }
            self.cutoff = cutoff;
        }

        // The mono processors need contiguous inputs. Skip both copies
        // at settled bypass, but always complete a ramp back to dry.
        for (side, filter) in self.filter.iter_mut().enumerate() {
            if cutoff != 0 || filter.transition_frames() != 0 {
                let mut plane: Mono = core::array::from_fn(|i| samples[i][side]);
                filter.process(&mut plane);
                for (frame, x) in samples.iter_mut().zip(&plane) {
                    frame[side] = *x;
                }
            }
        }

        let room = level(s.insert_amount(Channel::Reverb).unsigned_abs());
        if room != 0 || self.room_gain != 0 {
            process_center(samples, |center| {
                send(&mut self.room, center, &mut self.room_gain, room, true);
            });
            if room == 0 {
                self.room.clear();
            }
        }
    }

    fn render(
        &mut self,
        index: usize,
        s: Settings,
        gap: u64,
        #[cfg(feature = "browser")] window: &crate::stream::Window,
        #[cfg(feature = "browser")] key: (&mut crate::key_lock::Processor, &crate::key_lock::Input),
        samples: &mut Stereo,
    ) -> Option<Clock> {
        #[cfg(feature = "browser")]
        if cfg!(target_os = "none") || s.usb {
            if self.cue != s.cue || s.usb_audio != crate::stream::State::Ready {
                key.0.reset(index);
            }
            // Retire the old returns once. Otherwise removing the drive
            // could unfreeze a delay from before the load.
            if self.cue != s.cue {
                self.cue = s.cue;
                self.filter = [DjFilter::default(); 2];
                self.cutoff = 0;
                if self.room_gain != 0 {
                    self.room.clear();
                    self.room_gain = 0;
                }
                self.position = 0;
                self.last_step = 0;
                self.gain = 0;
                self.peaks = [0; 2];
            }
            if s.usb_audio != crate::stream::State::Ready {
                self.position = 0;
                self.peaks = [0; 2];
                self.last_step = 0;
                self.gain = 0;
                return None;
            }

            // The reader has already advanced by the PCM copied for this
            // job. Freeze the beat clock on pause or starvation. Do not
            // consume another block to compensate for a missed DAC slot.
            let start = self.position;
            let (motor, travel) = usb_motion(&s, window.active(), window.travel());
            self.platter.motor = motor;
            self.position = start.wrapping_add_signed(travel);
            key.0.render(index, s, key.1, window, self.last, samples);
            return Some(self.finish(s, start, window.active(), samples));
        }

        // A cue supersedes the elapsed time. Only the motor runs during
        // skipped DAC frames. Extrapolating the last wheel velocity here
        // would spend the same finite displacement twice.
        if self.cue != s.cue {
            #[cfg(not(feature = "browser"))]
            {
                self.position = 0;
            }
            #[cfg(feature = "browser")]
            {
                self.position = s.seek;
                self.platter = Platter::new();
            }
            self.cue = s.cue;
        } else {
            #[cfg(feature = "browser")]
            let previous = self.platter.motor;
            #[cfg(not(feature = "browser"))]
            let previous = self.last_step;
            self.position = self
                .position
                .wrapping_add(gap.wrapping_mul(previous.cast_unsigned()));
        }
        let start = self.position;
        let motor = step(s);
        #[cfg(feature = "browser")]
        let (previous, current) = {
            self.platter.motor = motor;
            let current = self.platter.motion(s);
            let prior = core::mem::replace(&mut self.platter.previous, current);
            (prior, current)
        };
        #[cfg(not(feature = "browser"))]
        let (previous, current) = (0_i64, 0_i64);

        // A block contains N = 128 frames. Linearly blend the previous
        // and current travel over N steps. This is a moving average of
        // the wheel velocity. It adds about 1.45 ms of group delay and
        // never smooths the motor, which also drives the beat effects.
        let moving = motor != 0 || previous != 0 || current != 0;
        if moving {
            #[cfg(feature = "browser")]
            if previous != 0 || current != 0 {
                // At sample i the interpolated travel per frame is
                // ((N - i)*previous + i*current) / N^2, for i = 1..N.
                // Each report gets a total weight of one over the two
                // ramps. Carry the low 14 bits even on a reverse stroke.
                let mut numerator = previous.wrapping_mul(128);
                let slope = current.wrapping_sub(previous);
                for sample in &mut *samples {
                    *sample = [tracks::sample(index, self.position); 2];
                    numerator = numerator.wrapping_add(slope);
                    let total = numerator.wrapping_add(self.platter.residue);
                    self.platter.residue = total & 16383;
                    self.position = self.position.wrapping_add_signed(motor + (total >> 14));
                }
            } else {
                self.play_motor(index, motor, samples);
            }
            #[cfg(not(feature = "browser"))]
            self.play_motor(index, motor, samples);
        }
        Some(self.finish(s, start, moving, samples))
    }

    fn finish(&mut self, s: Settings, start: u64, moving: bool, samples: &mut Stereo) -> Clock {
        if moving {
            self.last = samples[OUTPUT_FRAMES - 1];
            // Resume can land at a crest. Bring in the source across
            // 64 frames, leaving any active effect tails uninterrupted.
            if self.last_step == 0 {
                for (i, frame) in (0..64).zip(samples.iter_mut()) {
                    *frame = frame.map(|x| x.attenuate(2 * i));
                }
            }
        } else if self.last_step != 0 {
            // Fade the last sample to silence without moving the stopped
            // platter. No signal enters the effects after this short ramp.
            for (i, frame) in (0..64).rev().zip(samples.iter_mut()) {
                *frame = self.last.map(|x| x.attenuate(2 * i));
            }
        }
        // Beat effects follow the signed mean velocity of this block.
        let delta = self.position.wrapping_sub(start).cast_signed() / 128;
        self.last_step = if moving && delta == 0 { 1 } else { delta };
        self.effects(s, samples);

        // The fader sets the signal entering the beat processor. Cutting
        // it silences the source but leaves feedback already in the line.
        // Advance the ramp once per frame so the two gains stay equal.
        let target = level(s.gain);
        #[cfg(feature = "browser")]
        let target = (target * i32::from(s.cross) + 64) >> 7;
        for frame in samples {
            self.gain += (target - self.gain).clamp(-2, 2);
            *frame = frame.map(|x| x.attenuate(self.gain));
        }

        Clock {
            start,
            delta,
            #[cfg(feature = "browser")]
            motor: self.platter.motor,
            #[cfg(not(feature = "browser"))]
            motor: delta,
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "The peak meter is clamped to one byte."
    )]
    fn mix(&mut self, samples: &Stereo, out: &mut OutputBlock) {
        // Reserve half the available range for each deck. Two full-scale
        // returns then sum to a value in [-2^23, 2^23 - 2] on either side.
        let mut peaks = [0; 2];
        for (frame, sum) in samples.iter().zip(out) {
            for side in 0..2 {
                let direct = frame[side].inner() >> 1;
                sum[side] += direct;
                peaks[side] = peaks[side].max(direct.unsigned_abs());
            }
        }
        // Map each side's 2^22 maximum to 255 and decay over about 1/4 s.
        for (meter, peak) in self.peaks.iter_mut().zip(peaks) {
            *meter = ((peak >> 14).min(255) as u8).max(meter.saturating_sub(3));
        }
    }
}

impl BeatUnit {
    fn new(echo: Delay<'static>) -> Self {
        Self {
            previous: BeatFx::new(),
            interval: None,
            echo,
            echo_gain: 0,
            flange: Flanger::new(RATE).expect("positive rate"),
            gate: Slicer::new(RATE).expect("positive rate"),
        }
    }

    /// Only the selected algorithm can hold audio. Echo and Spiral
    /// share one feedback line and cannot inherit each other's samples.
    fn clear(&mut self) {
        match self.previous.beat {
            Beat::Echo | Beat::Spiral => {
                self.echo.clear();
                self.echo_gain = 0;
            }
            Beat::Flanger => self.flange = Flanger::new(RATE).expect("positive rate"),
            Beat::Slicer => self.gate = Slicer::new(RATE).expect("positive rate"),
        }
    }

    /// Never send a previous assignment's tail to a new source. Ordinary
    /// bypass gets one last block so the wet ramp can reach zero first.
    fn select(&mut self, fx: BeatFx, jumped: bool) -> bool {
        let old = self.previous;
        let reset = jumped || old.route != fx.route || old.beat != fx.beat;
        let active = old.enabled && old.depth != 0;
        if active && reset {
            self.clear();
        }
        if reset || !fx.enabled || fx.depth == 0 {
            self.interval = None;
        }
        self.previous = fx;
        (fx.enabled && fx.depth != 0) || (active && !reset)
    }

    /// A disconnected return cannot render its usual bypass ramp. Discard
    /// pending feedback once, so reconnecting cannot replay old audio.
    fn retire(&mut self) {
        self.select(
            BeatFx {
                enabled: false,
                ..self.previous
            },
            true,
        );
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Flanger mix and slicer depth are Q7 levels bounded by 128."
    )]
    fn process(&mut self, clock: Clock, frames: &mut Stereo) {
        let fx = self.previous;
        let depth = if fx.enabled { fx.depth } else { 0 };

        let phase = clock.phase(fx.division);
        match fx.beat {
            Beat::Echo | Beat::Spiral => {
                // Tap spacing follows the motor. Keep the last tap on pause.
                if depth != 0 && clock.motor != 0 {
                    let (division, frames) = delay_tap(clock.motor.unsigned_abs(), fx.division);
                    self.interval = Some(division);
                    self.echo.set_time(frames);
                }
                process_center(frames, |center| {
                    if fx.beat == Beat::Spiral {
                        self.echo.spiral(center, depth);
                    } else {
                        send(
                            &mut self.echo,
                            center,
                            &mut self.echo_gain,
                            level(depth),
                            false,
                        );
                    }
                });
            }
            Beat::Flanger => {
                if depth != 0 {
                    self.flange.set_controls(FlangerControls {
                        mix: (level(depth) / 2).unsigned_abs() as u8,
                        ..FlangerControls::INITIAL
                    });
                    self.flange.set_phase(phase);
                } else {
                    self.flange.bypass();
                }
                process_center(frames, |center| {
                    for x in center {
                        *x = self.flange.tick(*x);
                    }
                });
            }
            Beat::Slicer => {
                self.gate.set_pattern(fx.gate_pattern());
                self.gate.set_controls(SlicerControls {
                    enabled: depth != 0,
                    depth: level(depth).unsigned_abs() as u8,
                });
                self.gate.set_phase(phase);
                // Gate both channels with the same envelope. Gating only
                // the center would leak the side signal in closed steps.
                let mut right = self.gate;
                for [l, r] in frames {
                    *l = self.gate.tick(*l);
                    *r = right.tick(*r);
                }
            }
        }
        if depth == 0 {
            self.clear();
        }
    }
}

pub(crate) struct Mixer {
    #[cfg(feature = "browser")]
    keys: crate::key_lock::Processor,
    decks: [Deck; 2],
    flat_eq: ThreeBandEq,
    beat: [BeatUnit; 2],
    drive: MasterDrive,
    next: u64,
    #[cfg(feature = "browser")]
    next_scratch: Option<u16>,
}
impl Mixer {
    #[inline(never)]
    pub fn new(
        store: &'static mut Storage,
        #[cfg(all(feature = "browser", target_os = "none"))] fft: Option<crate::key_lock::fft::Fft>,
    ) -> Self {
        #[cfg(all(feature = "browser", not(target_os = "none")))]
        let fft = crate::key_lock::fft::Fft::new();
        // Construct each pair explicitly. Mapping over the borrowed
        // arrays leaves extra temporaries on CPU0's startup stack.
        let [a, b] = &mut store.rooms;
        let [first, second] = &mut store.lines;
        let flat_eq = ThreeBandEq::new(RATE).expect("positive rate");
        Self {
            // Cache a pristine EQ so a cue can discard both crossover
            // histories without computing new filter poles on CPU1.
            flat_eq,
            decks: [Deck::new(a), Deck::new(b)],
            beat: [first.unit(), second.unit()],
            drive: MasterDrive::new(),
            #[cfg(feature = "browser")]
            keys: crate::key_lock::Processor::new(&mut store.keys, fft),
            next: 0,
            #[cfg(feature = "browser")]
            next_scratch: Some(0),
        }
    }
    // Keep the one-shot scratch and its startup checks out of the
    // SRAM-resident worker loop once either deck takes over.
    #[cfg(feature = "browser")]
    #[inline(never)]
    fn intro(&mut self, b: &mut Block, gap: u64) -> bool {
        use crate::startup::Intro;

        // The DAC is primed before the LCD task can even run. Return
        // silent blocks advertising frame zero until its first flush.
        // Once audible, count skipped DAC blocks too, so the picture
        // and scratch follow the same head. HOME or a deck takes over
        // permanently, including during a slow first USB enumeration.
        if let Some(next) = self.next_scratch.take()
            && b.intro != Intro::Skip
            && b.settings.iter().all(|d| {
                d.usb_audio == crate::stream::State::Empty
                    && !d.playing
                    && !d.hold
                    && d.jog == 0
                    && d.scrub == 0
                    && d.cue == 0
            })
        {
            let key = if next == 0 {
                0
            } else {
                next.saturating_add(u16::try_from(gap / OUTPUT_FRAMES as u64).unwrap_or(u16::MAX))
            };
            if key < 350 {
                if b.intro == Intro::Visible {
                    tracks::scratch(key, &mut b.pcm);
                    self.next_scratch = Some(key + 1);
                } else {
                    self.next_scratch = Some(0);
                }
                b.status.splash = Some(key);
                return true;
            }
        }
        false
    }
}
impl Render for Mixer {
    type Block = Block;
    fn render(&mut self, first_frame: u64, b: &mut Block) {
        let before = fm1::time::cycles();
        let gap = first_frame.wrapping_sub(self.next);
        self.next = first_frame.wrapping_add(OUTPUT_FRAMES as u64);
        b.pcm.fill([0; 2]);
        b.status.reduction_db = 0;
        b.status.fx_steps = [None; 3];
        #[cfg(feature = "browser")]
        {
            b.status.splash = None;
            b.status.starvation = 0;

            if self.next_scratch.is_some() && self.intro(b, gap) {
                b.status.render_us = fm1::time::cycles().wrapping_sub(before).div_ceil(24);
                return;
            }
        }
        // The master borrows A's processor. A route change clears it via
        // select(), while B has no release block on the new route. Allow
        // the master a final bypass ramp if neither strip is taking over.
        let old = self.beat[0].previous;
        let master = b.fx.master()
            || (old.route == Route::Master
                && old.enabled
                && !b.fx.unit(Route::A).enabled
                && !b.fx.unit(Route::B).enabled);
        if master {
            self.beat[1].retire();
        }
        let mut master_jumped = false;
        let mut master_clock = Clock::default();
        let mut samples = [[I24::SILENCE; 2]; OUTPUT_FRAMES];
        for (i, d) in self.decks.iter_mut().enumerate() {
            #[cfg(feature = "browser")]
            {
                b.status.elapsed[i] = b.usb[i].seconds;
                b.status.starvation += u32::from(b.usb[i].starved);
            }
            if i != 0 {
                samples.fill([I24::SILENCE; 2]);
            }
            // A cue invalidates just its own strip or the shared master.
            let jumped = d.cue != b.settings[i].cue;
            master_jumped |= jumped;
            if jumped {
                d.eq = [self.flat_eq; 2];
            }
            if let Some(clock) = d.render(
                i,
                b.settings[i],
                gap,
                #[cfg(feature = "browser")]
                &b.usb[i],
                #[cfg(feature = "browser")]
                (&mut self.keys, &b.analysis),
                &mut samples,
            ) {
                // Prefer A while it plays. A held platter or an empty USB
                // window can stop its clock without clearing PLAY. Follow
                // a moving B then, so a closed Slicer cannot mute both.
                if i == 0
                    || (clock.delta != 0 && (!b.settings[0].playing || master_clock.delta == 0))
                {
                    master_clock = clock;
                }
                let fx = b.fx.unit(Route::DECKS[i]);
                if !master && self.beat[i].select(fx, jumped) {
                    self.beat[i].process(clock, &mut samples);
                }
                // Preview bypassed effects at their requested interval.
                // Master borrows A's delay so its fitted tap cannot clock A.
                let fitted = if master { None } else { self.beat[i].interval };
                b.status.fx_steps[i] = clock.key(fitted.unwrap_or(fx.division));
                // The built-in records are mono. Only the standalone
                // demos place A slightly left and B slightly right. For
                // a half-scale direct sample d the far side is 7*d/8.
                // The final factor of two comes from mix below.
                #[cfg(not(feature = "browser"))]
                for frame in &mut samples {
                    let direct = frame[i].inner() >> 1;
                    frame[1 - i] = I24::new_unchecked((direct * 7) >> 2);
                }
                d.mix(&samples, &mut b.pcm);
            } else if !master {
                // A rejected USB stream has no release block. Retire this
                // assignment once, even when the decoder failed without a
                // cue change. A temporary underrun still returns a clock.
                self.beat[i].retire();
            }
            // Five fractional bits resolve 32 rows per beat. Seven more
            // bits count the 128 beats before the record loops.
            b.status.rows[i] = u16::try_from((d.position >> 27) & 4095).expect("12-bit row");
            b.status.levels[i] = d.peaks;
            #[cfg(feature = "browser")]
            {
                b.status.positions[i] = d.position & ((1 << 39) - 1);
                b.status.revisions[i] = b.settings[i].cue;
                #[cfg(feature = "browser")]
                if b.settings[i].usb {
                    // Markers follow the source, independent of pitch and
                    // the cyclic beat clock used for effects.
                    b.status.positions[i] = u64::from(b.usb[i].frame);
                }
            }
        }
        #[cfg(feature = "browser")]
        {
            b.status.key_fault = self.keys.failed();
            b.status.locked = self.keys.active();
            b.status.lock_us = self.keys.take_timings();
        }
        if master && self.beat[0].select(b.fx.unit(Route::Master), master_jumped) {
            // Both deck contributions fit Q23 by construction. Reuse
            // the idle strip buffer to process the master in the same units.
            for (frame, sum) in samples.iter_mut().zip(&b.pcm) {
                *frame = sum.map(I24::new_unchecked);
            }
            self.beat[0].process(master_clock, &mut samples);
            for (sum, frame) in b.pcm.iter_mut().zip(&samples) {
                *sum = frame.map(I24::inner);
            }
        }
        // This final insert follows either routing, including effect tails.
        // The physical MASTER pot still controls the DAC after this block.
        b.status.reduction_db = self.drive.process(&mut b.pcm, b.drive_db);
        b.status.intervals = if master {
            [None, None, self.beat[0].interval]
        } else {
            [self.beat[0].interval, self.beat[1].interval, None]
        };
        let division = b.status.intervals[2].unwrap_or(b.fx.unit(Route::Master).division);
        b.status.fx_steps[2] = master_clock.key(division);
        b.status.render_us = fm1::time::cycles().wrapping_sub(before).div_ceil(24);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const N: u64 = OUTPUT_FRAMES as u64;

    #[cfg(feature = "browser")]
    #[test]
    fn startup_is_bounded_and_play_dismisses_it() {
        let mut m = player();
        let mut b = Block::new();
        b.intro = crate::startup::Intro::Pending;
        // A slow mount can keep the display busy longer than the entire
        // cue. No audio or part of the visible motion may be consumed.
        for half in 0..500 {
            m.render(half * N, &mut b);
            assert_eq!(b.pcm, [[0; 2]; OUTPUT_FRAMES]);
            assert_eq!(b.status.splash, Some(0));
        }
        b.intro.presented();
        let mut peak = 0;
        for half in 0..350 {
            m.render((500 + half) * N, &mut b);
            assert_eq!(b.status.splash.map(u64::from), Some(half));
            assert_eq!(b.status.positions, [0, 0]);
            for frame in b.pcm {
                peak = peak.max(frame[0].unsigned_abs());
                assert_eq!(frame[0], frame[1]);
            }
        }
        assert!((1..=1_572_864).contains(&peak));
        m.render(850 * N, &mut b);
        assert_eq!(b.status.splash, None);
        assert_eq!(b.pcm, [[0; 2]; OUTPUT_FRAMES]);

        let mut m = player();
        b.settings[0].playing = true;
        m.render(0, &mut b);
        assert!(b.status.positions[0] > 0);
        assert_eq!(b.status.splash, None);
        b.settings[0].playing = false;
        m.render(N, &mut b);
        assert_eq!(b.status.splash, None);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn first_visible_frame_starts_the_clock_and_home_cancels_even_in_flight() {
        use crate::startup::Intro;
        let mut m = player();
        let mut b = Block::new();
        b.intro = Intro::Pending;
        m.render(0, &mut b);
        b.intro.presented();
        m.render(400 * N, &mut b);
        assert_eq!(b.status.splash, Some(0));
        m.render(408 * N, &mut b);
        assert_eq!(b.status.splash, Some(8));
        b.intro = Intro::Skip;
        b.intro.presented();
        m.render(409 * N, &mut b);
        assert_eq!(b.status.splash, None);
        b.intro = Intro::Visible;
        m.render(410 * N, &mut b);
        assert_eq!(b.status.splash, None);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn usb_is_silent_even_with_motion_and_leaves_the_other_strip_alone() {
        let mut mixer = player();
        let mut b = Block::new();
        b.settings[0].playing = true;
        mixer.render(0, &mut b);
        b.settings[0].usb = true;
        b.settings[0].jog = 42;
        b.settings[0].scrub = 1;
        mixer.render(128, &mut b);
        assert!(b.pcm.iter().all(|frame| *frame == [0; 2]));
        assert_eq!(b.status.levels[0], [0; 2]);
        b.settings[1].playing = true;
        mixer.render(256, &mut b);
        assert_eq!(b.status.positions[0], 0);
        assert_ne!(b.status.positions[1], 0);

        // B's exact output should match a run with A stopped throughout.
        let mut reference = player();
        let mut other = Block::new();
        reference.render(0, &mut other);
        reference.render(128, &mut other);
        other.settings[1].playing = true;
        reference.render(256, &mut other);
        assert_eq!(b.pcm, other.pcm);
    }

    fn player() -> Mixer {
        Mixer::new(Box::leak(Box::new(Storage::new())))
    }

    #[test]
    fn limiter_follows_both_effect_routes_and_publishes_only_accepted_reduction() {
        let (mut dry, mut driven) = (player(), player());
        let (mut a, mut b) = (Block::new(), Block::new());
        let mut reference = MasterDrive::new();
        let mut status = Status::default();
        for deck in &mut a.settings {
            deck.playing = true;
            deck.gain = 100;
        }
        b.settings = a.settings;
        let mut louder = [false; 2];
        for half in 0..96 {
            let master = half >= 48;
            let route = if master { Route::Master } else { Route::B };
            a.fx.enable(route, true);
            *a.fx.unit_mut(route) = full(Beat::Echo, route);
            b.fx = a.fx;
            b.drive_db = if half < 94 { 12 } else { 0 };
            dry.render(half * N, &mut a);
            driven.render(half * N, &mut b);
            louder[usize::from(master)] |= b.pcm != a.pcm;
            assert_eq!(a.status.levels, b.status.levels);
            assert_eq!(a.status.rows, b.status.rows);
            assert_eq!(a.status.reduction_db, 0);
            if half == 95 {
                assert_eq!(a.pcm, b.pcm);
            }
            let expected = reference.process(&mut a.pcm, b.drive_db);
            assert_eq!(a.pcm, b.pcm);
            assert_eq!(b.status.reduction_db, expected);
            status.refill(false, Some(&b.status), 0);
            status.refill(false, None, 0);
            assert_eq!(status.reduction_db, expected);
        }
        assert_eq!(louder, [true; 2]);
    }

    #[cfg(not(feature = "browser"))]
    #[test]
    fn built_in_mono_records_keep_their_opposite_pans() {
        for deck in 0..2 {
            let mut mixer = player();
            let mut b = Block::new();
            b.settings[deck].playing = true;
            let mut audible = false;
            for half in 0..8 {
                mixer.render(half * N, &mut b);
                for frame in b.pcm {
                    audible |= frame[deck] != 0;
                    assert_eq!(frame[1 - deck], (frame[deck] * 7) >> 3);
                }
            }
            assert!(audible);
        }
    }

    #[test]
    fn transport_ramps_and_fader_preserve_an_antiphase_pair() {
        let mut mixer = player();
        let deck = &mut mixer.decks[0];
        let mut s = Controls::new().decks[0];
        s.gain = 100;

        // Use a multiple of both ramp denominators so any residual sum
        // means that the two channels saw different gain or timing.
        let x = 1 << 20;
        let dry = [[x, -x].map(I24::new_unchecked); OUTPUT_FRAMES];
        let mut samples = dry;
        deck.finish(s, 0, true, &mut samples);
        assert_eq!(samples[0], [I24::SILENCE; 2]);
        assert_eq!(samples[64..], dry[64..]);
        assert!(samples.iter().all(|[l, r]| l.inner() == -r.inner()));

        s.gain = 50;
        samples = dry;
        deck.finish(s, 0, true, &mut samples);
        let mut out = [[0; 2]; OUTPUT_FRAMES];
        deck.mix(&samples, &mut out);
        assert!(out.iter().all(|[l, r]| *l == -*r));
        assert_eq!(out[127], [x / 4, -x / 4]);

        // Each side fades from its own last sample when motion stops.
        samples.fill([I24::SILENCE; 2]);
        deck.finish(s, 0, false, &mut samples);
        assert_eq!(samples[0].map(I24::inner), [63 * x / 128, -63 * x / 128]);
        assert!(samples[64..].iter().all(|f| *f == [I24::SILENCE; 2]));
    }

    #[test]
    fn independent_insert_histories_and_meters_keep_a_silent_channel_silent() {
        for (side, s) in Controls::new().decks.into_iter().enumerate() {
            let mut mixer = player();
            let deck = &mut mixer.decks[side];
            let mut s = s;
            s.amount = -20;
            #[cfg(feature = "browser")]
            {
                s.eq = [6, -3, 9];
            }
            // Follow the source through a control change, a silent tail,
            // and bypass. A shared crossover or pole would leak across.
            for block in 0..4 {
                let mut frames = [[I24::SILENCE; 2]; OUTPUT_FRAMES];
                if block != 2 {
                    frames.iter_mut().for_each(|frame| {
                        frame[side] = I24::new_unchecked(1 << 20);
                    });
                }
                if block == 1 {
                    s.amount = 25;
                } else if block == 3 {
                    s.amount = 0;
                }
                deck.finish(s, 0, true, &mut frames);
                let mut out = [[0; 2]; OUTPUT_FRAMES];
                deck.mix(&frames, &mut out);
                assert!(out.iter().all(|frame| frame[1 - side] == 0));
                assert_eq!(deck.peaks[1 - side], 0);
                assert!(deck.peaks[side] > 0);
            }
        }
    }

    #[test]
    fn room_preserves_the_side_signal_even_while_the_tail_rings() {
        let mut mixer = player();
        let deck = &mut mixer.decks[0];
        let mut s = Controls::new().decks[0];
        s.channel = Channel::Reverb;
        s.amount = 100;
        let x = 1 << 18;
        let mut heard_tail = false;
        for block in 0..64 {
            let input = if block == 0 { [x, x] } else { [x, -x] };
            let mut samples = [input.map(I24::new_unchecked); OUTPUT_FRAMES];
            deck.effects(s, &mut samples);
            for [l, r] in samples {
                assert_eq!(l.inner() - r.inner(), input[0] - input[1]);
                heard_tail |= block != 0 && l.inner() != x;
            }
        }
        assert!(heard_tail);
    }

    #[test]
    fn channel_eq_preserves_neutral_samples_and_finishes_each_edit_in_half_a_block() {
        let mut mixer = player();
        let mut s = Controls::new().decks[0];
        let rail = [I24::MIN, I24::MAX, I24::SILENCE, I24::new_unchecked(-17)];
        let dry = core::array::from_fn(|i| [rail[i % 4], rail[(i + 1) % 4]]);
        let mut samples = dry;
        mixer.decks[0].effects(s, &mut samples);
        assert_eq!(samples, dry);

        // Equal band cuts attenuate the whole spectrum. At -12 dB a
        // sample retains roughly 25.12% of its amplitude after the ramp.
        s.eq = [-12; 3];
        mixer.decks[0].effects(s, &mut samples);
        assert!((2_106_000..2_108_000).contains(&samples[65][0].inner()));
        assert!((2_106_000..2_108_000).contains(&samples[64][1].inner()));
        s.eq = [0; 3];
        samples = dry;
        mixer.decks[0].effects(s, &mut samples);
        assert_ne!(samples[0], dry[0]);
        assert_eq!(samples[63..], dry[63..]);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn jumping_one_deck_discards_only_its_crossover_history() {
        let mut mixer = player();
        let mut b = Block::new();
        for (d, s) in mixer.decks.iter_mut().zip(&mut b.settings) {
            // Excite both bass filters with DC. On the next silent block
            // only B should retain the decay from the previous audio.
            s.eq = [12, 0, 0];
            d.effects(*s, &mut [[I24::new_unchecked(1 << 19); 2]; OUTPUT_FRAMES]);
            #[cfg(feature = "browser")]
            {
                s.usb = true;
                s.usb_audio = crate::stream::State::Ready;
            }
        }
        b.settings[0].jump(0);
        // Model a buffered cue. The decoder can supply the new window
        // immediately, so a loading state cannot mask a stale tail.
        #[cfg(feature = "browser")]
        {
            b.settings[0].usb_audio = crate::stream::State::Ready;
        }
        mixer.render(0, &mut b);
        assert_eq!(b.status.levels[0], [0; 2]);
        assert!(b.status.levels[1][1] > 0);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn reverb_keeps_the_controller_filter_in_front_of_the_room() {
        let mut mixer = player();
        let [mut panel, mut controller] = Controls::new().decks;
        panel.amount = 37;
        controller.amount = panel.amount;
        controller.select_insert(Channel::Reverb);
        let dry = [[I24::new_unchecked(1 << 19); 2]; OUTPUT_FRAMES];
        let mut a = dry;
        let mut b = dry;
        mixer.decks[0].effects(panel, &mut a);
        mixer.decks[1].effects(controller, &mut b);
        assert_eq!(a, b);
        assert!(b[127].iter().all(|x| x.inner().unsigned_abs() < 4));

        // Raising the room send must leave the high-pass cutoff alone.
        controller.amount = 50;
        mixer.decks[1].effects(controller, &mut b);
        assert_eq!(mixer.decks[1].cutoff, mixer.decks[0].cutoff);
        assert_eq!(mixer.decks[1].room_gain, level(50));
        controller.select_insert(Channel::Filter);
        mixer.decks[1].effects(controller, &mut b);
        assert_eq!(mixer.decks[1].cutoff, mixer.decks[0].cutoff);
        assert_eq!(mixer.decks[1].room_gain, level(50));
    }

    fn full(beat: Beat, route: Route) -> BeatFx {
        BeatFx {
            beat,
            route,
            enabled: true,
            depth: 100,
            division: 0,
            ..BeatFx::new()
        }
    }

    #[test]
    fn long_modulation_cycles_follow_the_platter_in_both_directions() {
        for (division, beats) in [(5, 4_i64), (6, 8), (7, 16)] {
            let quarter = beats << 30_u32;
            for direction in [-1_i64, 1] {
                let clock = Clock {
                    start: (direction * quarter).cast_unsigned(),
                    delta: direction * (1 << 20),
                    motor: 0,
                };
                let phase = clock.phase(division);
                let expected = if direction > 0 { 1 << 30 } else { 3 << 30 };
                assert_eq!(phase.phase, Some(expected));
                assert_eq!(
                    i64::from(phase.increment.cast_signed()),
                    clock.delta / beats
                );
            }
        }
    }

    #[test]
    fn four_beat_impulse_survives_stop_on_both_units() {
        let mut mixer = player();
        // At 120 BPM a full bar takes two seconds, or 88,235 DAC
        // frames. A short burst keeps the box-filtered return audible.
        for (unit, beat, route) in [(0, Beat::Echo, Route::A), (1, Beat::Spiral, Route::B)] {
            let fx = BeatFx {
                division: 5,
                ..full(beat, route)
            };
            let processor = &mut mixer.beat[unit];
            assert!(processor.select(fx, false));
            let mut out = [[I24::new_unchecked(1 << 20); 2]; OUTPUT_FRAMES];
            processor.process(
                Clock {
                    motor: 194_705,
                    ..Clock::default()
                },
                &mut out,
            );
            assert_eq!(processor.interval, Some(5));
            // No more source or motor motion. The first return should
            // still arrive at the old tap, within one filter window.
            let mut first = None;
            for block in 1..710 {
                out.fill([I24::SILENCE; 2]);
                processor.process(Clock::default(), &mut out);
                if let Some(offset) = out.iter().position(|frame| frame[0].inner() != 0) {
                    first = Some(block * OUTPUT_FRAMES + offset);
                    break;
                }
            }
            assert!(matches!(first, Some(88_219..=88_251)), "{beat:?} {first:?}");
        }
    }

    #[cfg(feature = "browser")]
    #[test]
    fn usb_delay_uses_real_tempo_and_restores_the_requested_interval() {
        let mut c = Controls::new();
        assert!(c.load_usb(0));
        c.decks[0].playing = true;
        for (bpm, expected) in [
            (0, (5, 82_720)),
            (12_000, (5, 88_235)),
            (9_000, (5, 117_647)),
            (8_000, (4, 66_177)),
            (14_000, (5, 75_630)),
        ] {
            c.set_bpm(0, bpm);
            let (motor, travel) = usb_motion(&c.decks[0], true, None);
            assert_eq!(travel, motor * 128);
            assert_eq!(delay_tap(motor.unsigned_abs(), 5), expected);
        }
        c.set_bpm(0, 9_000);
        c.decks[0].pitch = -1;
        let (slow, _) = usb_motion(&c.decks[0], true, None);
        assert_eq!(delay_tap(slow.unsigned_abs(), 5).0, 4);
        c.decks[0].pitch = 0;
        let (normal, _) = usb_motion(&c.decks[0], true, None);
        assert_eq!(delay_tap(normal.unsigned_abs(), 5).0, 5);
        assert_eq!(usb_motion(&c.decks[0], false, None), (0, 0));
    }

    #[cfg(feature = "browser")]
    #[test]
    fn hand_moves_phase_without_retiming_the_feedback() {
        let mut c = Controls::new();
        c.set_bpm(0, 12_000);
        let deck = &mut c.decks[0];
        deck.playing = true;
        deck.hold = true;
        // A hundredth of a second at 120 BPM is 1/50 of a beat.
        let phase = (1_i64 << 32) / 50;
        for (frames, rate48) in [(441, false), (480, true)] {
            let reverse = Some((-frames << 16, rate48));
            assert_eq!(usb_motion(deck, true, reverse), (0, -phase));
            deck.hold = false;
            deck.scrub = 1;
            let forward = Some((frames << 16, rate48));
            assert_eq!(usb_motion(deck, true, forward), (0, phase));
            deck.scrub = 0;
            deck.hold = true;
        }
    }

    #[test]
    fn slicer_closes_the_side_signal_in_lockstep_with_the_center() {
        let mut mixer = player();
        assert!(mixer.beat[1].select(full(Beat::Slicer, Route::B), false));
        let mut samples = [[1 << 20, -(1 << 20)].map(I24::new_unchecked); OUTPUT_FRAMES];
        // At division zero, 1/16 beat is halfway through a 1/8-beat cycle.
        // Freeze the clock there so the gate has time to reach silence.
        let closed = Clock {
            start: 1 << 28,
            ..Clock::default()
        };
        mixer.beat[1].process(closed, &mut samples);
        assert!(samples[0][0].inner() > 0);
        assert!(samples.iter().all(|[l, r]| l.inner() == -r.inner()));
        assert_eq!(samples[64..], [[I24::SILENCE; 2]; 64]);
    }

    #[test]
    fn editing_a_running_gate_changes_both_channels_at_the_displayed_key() {
        let mut mixer = player();
        let unit = &mut mixer.beat[0];
        let mut fx = full(Beat::Slicer, Route::A);
        fx.division = 3;
        let signal = [1 << 20, -(1 << 20)].map(I24::new_unchecked);
        for delta in [1, -1] {
            let clock = Clock {
                start: (1 << 31) + (1 << 29),
                delta,
                motor: 0,
            };
            assert_eq!(clock.key(fx.division), Some(2));
            for (bits, expected) in [
                (0b0100, signal),
                (0b0011, [I24::SILENCE; 2]),
                (0b1111, signal),
            ] {
                fx.pattern = Some(wavegraph_fx::StepPattern::from_bits(bits));
                assert!(unit.select(fx, false));
                let mut samples = [signal; OUTPUT_FRAMES];
                unit.process(clock, &mut samples);
                assert_eq!(samples[64..], [expected; 64]);
            }
        }
        assert_eq!(Clock::default().key(3), None);
    }

    #[test]
    fn routing_one_strip_preserves_the_other_room_and_transport() {
        for (selected, route) in [Route::A, Route::B].into_iter().enumerate() {
            let (mut pair, mut wet, mut dry) = (player(), player(), player());
            let (mut both, mut one, mut other) = (Block::new(), Block::new(), Block::new());
            for (i, deck) in both.settings.iter_mut().enumerate() {
                deck.playing = true;
                deck.channel = Channel::Reverb;
                deck.amount = [25, 74][i];
                deck.pitch = [-50, 80][i];
            }
            *both.fx.unit_mut(route) = full(Beat::Slicer, route);
            one.fx = both.fx;
            one.settings[selected] = both.settings[selected];
            other.settings[1 - selected] = both.settings[1 - selected];

            // A shared reverb history or a gate after summing the strips
            // would change the unselected strip's independent contribution.
            for half in 0..64 {
                let first = half * N;
                pair.render(first, &mut both);
                wet.render(first, &mut one);
                dry.render(first, &mut other);
                for ((mix, a), b) in both
                    .pcm
                    .as_flattened()
                    .iter()
                    .zip(one.pcm.as_flattened())
                    .zip(other.pcm.as_flattened())
                {
                    assert_eq!(*mix, a + b);
                }
                assert_eq!(both.status.rows[selected], one.status.rows[selected]);
                assert_eq!(
                    both.status.rows[1 - selected],
                    other.status.rows[1 - selected]
                );
            }
        }
    }

    #[test]
    fn two_feedback_returns_match_the_sum_of_independent_decks() {
        let (mut pair, mut left, mut right) = (player(), player(), player());
        let (mut both, mut a, mut b) = (Block::new(), Block::new(), Block::new());
        for (i, deck) in both.settings.iter_mut().enumerate() {
            deck.playing = true;
            deck.pitch = [-60, 80][i];
        }
        *both.fx.unit_mut(Route::A) = full(Beat::Echo, Route::A);
        *both.fx.unit_mut(Route::B) = BeatFx {
            division: 1,
            ..full(Beat::Spiral, Route::B)
        };
        *a.fx.unit_mut(Route::A) = both.fx.unit(Route::A);
        *b.fx.unit_mut(Route::B) = both.fx.unit(Route::B);

        let mut heard_a = false;
        let mut heard_b = false;
        for half in 0..80 {
            // Both inputs stop before the first repeat. A's echo arrives
            // near block 22. Cue A before B's longer repeat is due, so a
            // shared reset would erase B's remaining feedback.
            if half == 12 {
                for deck in &mut both.settings {
                    deck.gain = 0;
                }
            }
            if half == 32 {
                both.settings[0].jump(0);
            }
            a.settings[0] = both.settings[0];
            b.settings[1] = both.settings[1];
            pair.render(half * N, &mut both);
            left.render(half * N, &mut a);
            right.render(half * N, &mut b);
            heard_a |= half >= 14 && a.pcm.iter().any(|x| *x != [0; 2]);
            heard_b |= half >= 32 && b.pcm.iter().any(|x| *x != [0; 2]);
            for (i, sample) in both.pcm.as_flattened().iter().enumerate() {
                assert_eq!(*sample, a.pcm.as_flattened()[i] + b.pcm.as_flattened()[i]);
            }
        }
        assert!(heard_a && heard_b);
    }

    #[test]
    fn switching_to_master_and_back_discards_both_strip_tails() {
        let mut mixer = player();
        let mut b = Block::new();
        for (i, route) in Route::DECKS.into_iter().enumerate() {
            b.settings[i].playing = true;
            *b.fx.unit_mut(route) = full(Beat::Echo, route);
        }
        for half in 0..80 {
            // Fill both lines, close the faders, and borrow A's line for
            // the master before either feedback tap has returned audio.
            match half {
                12 => {
                    for deck in &mut b.settings {
                        deck.gain = 0;
                    }
                }
                14 => b.fx.enable(Route::Master, true),
                16 => {
                    for route in Route::DECKS {
                        b.fx.enable(route, true);
                    }
                }
                _ => {}
            }
            mixer.render(half * N, &mut b);
            if half >= 14 {
                assert_eq!(b.pcm, [[0; 2]; OUTPUT_FRAMES]);
            }
        }
    }

    #[test]
    fn master_gate_tracks_a_until_only_b_is_playing() {
        let mut mixer = player();
        let mut b = Block::new();
        for deck in &mut b.settings {
            deck.playing = true;
        }
        *b.fx.unit_mut(Route::Master) = full(Beat::Slicer, Route::Master);
        // B is half a 1/8-beat period ahead of A. The first half
        // passes audio and the second half closes both channels.
        mixer.decks[1].position = 1 << 28;
        for half in 0..4 {
            mixer.render(half * N, &mut b);
        }
        assert!(b.pcm.iter().any(|frame| *frame != [0; 2]));
        let mut panel = Status::default();
        assert_eq!(b.status.fx_steps[2], Some(0));
        panel.refill(false, Some(&b.status), 0);
        b.settings[0].playing = false;
        mixer.render(4 * N, &mut b);
        assert_eq!(b.pcm[64..], [[0; 2]; 64]);
        assert_eq!(b.status.fx_steps[2], Some(1));
        panel.refill(true, None, 0);
        assert_eq!(panel.fx_steps[2], Some(0));
        panel.refill(false, Some(&b.status), 0);
        assert_eq!(panel.fx_steps[2], Some(1));
    }

    #[cfg(feature = "browser")]
    #[test]
    fn master_slicer_follows_b_when_a_is_held_or_starved_with_play_still_on() {
        for starved in [false, true] {
            let mut mixer = player();
            let mut b = Block::new();
            *b.fx.unit_mut(Route::Master) = full(Beat::Slicer, Route::Master);
            b.settings[0].playing = true;
            b.settings[1].playing = true;
            b.settings[0].hold = !starved;
            b.settings[0].usb = starved;
            b.settings[0].usb_audio = crate::stream::State::Ready;
            b.usb[0].starved = starved;

            // Freeze A on the first closed cell and run B on an open cell.
            // Without a clock handoff the gate stays closed after its ramp.
            mixer.decks[0].position = 1 << 28;
            for half in 0..4 {
                mixer.render(half * N, &mut b);
            }
            assert_eq!(mixer.decks[0].position, 1 << 28);
            assert!(b.pcm.iter().any(|frame| *frame != [0; 2]));

            // A takes the lead as soon as it moves again. Its gate is
            // still closed even though B has yet to reach the midpoint.
            b.settings[0].hold = false;
            b.settings[0].usb = false;
            b.usb[0].starved = false;
            mixer.render(4 * N, &mut b);
            assert_eq!(b.pcm[64..], [[0; 2]; 64]);
        }
    }

    #[cfg(feature = "browser")]
    #[test]
    fn decoder_failure_without_a_cue_retires_the_routed_delay_before_bypass() {
        for beat in [Beat::Echo, Beat::Spiral] {
            let mut mixer = player();
            let mut b = Block::new();
            b.settings[0].playing = true;
            *b.fx.unit_mut(Route::A) = full(beat, Route::A);
            // Fill the line from the host record. The first return is
            // due near block 20, after the decoder failure and bypass.
            for half in 0..12 {
                mixer.render(half * N, &mut b);
            }
            assert!(b.pcm.iter().any(|frame| *frame != [0; 2]));
            b.settings[0].playing = false;
            b.settings[0].usb = true;
            b.settings[0].usb_audio = crate::stream::State::Failed;
            mixer.render(12 * N, &mut b);
            b.fx.enable(Route::A, false);
            mixer.render(13 * N, &mut b);

            // Reconnect the same processor to a stopped source. Any
            // audible return here came from the failed decoder's line.
            b.settings[0].usb = false;
            b.fx.enable(Route::A, true);
            for half in 14..60 {
                mixer.render(half * N, &mut b);
                assert_eq!(b.pcm, [[0; 2]; OUTPUT_FRAMES], "{beat:?}");
            }
        }
    }

    #[test]
    fn master_preserves_stereo_difference_and_signed_limits_at_full_depth() {
        let mut mixer = player();
        let mut source = Controls::new().decks[0];
        source.playing = true;
        let motor = step(source);
        for beat in [Beat::Echo, Beat::Spiral, Beat::Flanger] {
            let mut clock = Clock {
                start: 0,
                delta: motor,
                motor,
            };
            assert!(mixer.beat[0].select(full(beat, Route::Master), false));
            // Put one side exactly on a rail, then reverse the polarity.
            // A wet peak can only use the headroom common to both sides.
            let mut changed = false;
            for half in 0..64 {
                let input = match half % 4 {
                    0 => [I24::MAX.inner(), 6_000_000],
                    1 => [-6_000_000, I24::MIN.inner()],
                    2 => [1_000_000, -500_000],
                    _ => [-600_000, 2_000_000],
                };
                let mut out = [input.map(I24::new_unchecked); OUTPUT_FRAMES];
                mixer.beat[0].process(clock, &mut out);
                clock.start += motor.cast_unsigned() * N;
                for frame in out {
                    let [l, r] = frame.map(I24::inner);
                    assert!(I24::new(l).is_some() && I24::new(r).is_some());
                    assert_eq!(l - r, input[0] - input[1]);
                    changed |= [l, r] != input;
                }
            }
            assert!(changed, "{beat:?}");
        }
    }

    #[test]
    fn fader_cuts_leave_feedback_but_reassignment_drops_old_audio() {
        for beat in [Beat::Echo, Beat::Spiral] {
            for change in 0..3 {
                let mut mixer = player();
                let mut b = Block::new();
                b.settings[0].playing = true;
                *b.fx.unit_mut(Route::A) = full(beat, Route::A);
                // The first eighth-beat repeat arrives near block 20.
                // Cut the input at block 12, before any repeat returns.
                let mut repeated = false;
                for half in 0..30 {
                    if half == 12 {
                        b.settings[0].gain = 0;
                    }
                    mixer.render(half * N, &mut b);
                    repeated |= half >= 14 && b.pcm.iter().any(|frame| *frame != [0; 2]);
                }
                assert!(repeated, "{beat:?}");

                // With the fader still closed the old feedback is the
                // only possible source. None may survive these changes.
                match change {
                    0 => {
                        b.fx.enable(Route::Master, true);
                        *b.fx.unit_mut(Route::Master) = full(beat, Route::Master);
                    }
                    1 => b.settings[0].jump(0),
                    _ => {
                        b.fx.unit_mut(Route::A).beat = if beat == Beat::Echo {
                            Beat::Spiral
                        } else {
                            Beat::Echo
                        }
                    }
                }
                for half in 30..80 {
                    mixer.render(half * N, &mut b);
                    assert_eq!(b.pcm, [[0; 2]; OUTPUT_FRAMES], "{beat:?}, change {change}");
                }
            }
        }
    }

    #[cfg(feature = "browser")]
    #[test]
    fn held_platter_preserves_exact_wheel_travel_across_a_missed_half() {
        let mut m = player();
        let mut b = Block::new();
        b.settings[0].playing = true;
        b.settings[0].hold = true;
        b.settings[0].jog = 4 * 248;
        for half in [0, 2, 3, 4] {
            m.render(half * N, &mut b);
        }
        // A revolution takes 1.8 s at 128 BPM. Rounding each quarter
        // tick can move its endpoint by at most 992/2 Q32 units.
        let turn = (384_u64 << 32) / 100;
        assert!(b.status.positions[0].abs_diff(turn) <= 496);
        b.settings[0].jog = 0;
        for half in 5..8 {
            m.render(half * N, &mut b);
        }
        assert_eq!(b.status.positions, [0, 0]);
        b.settings[0].hold = false;
        m.render(8 * N, &mut b);
        assert!(b.status.positions[0] > 0);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn timestamped_drag_wraps_reverses_and_settles_exactly() {
        let mut m = player();
        let mut b = Block::new();
        b.settings[0].hold = true;
        let mut last = 0;
        for block in 0..132_u64 {
            if block < 120 && block.is_multiple_of(5) {
                let d = &mut b.settings[0];
                d.jog += if block < 60 { 4 } else { -4 };
                let elapsed = u16::try_from(block * 3).expect("under 400 ms");
                d.jog_ms = Some((8180 + elapsed) & 8191);
            }
            m.render(block * N, &mut b);
            let pos = b.status.positions[0];
            if (10..60).contains(&block) {
                assert!(pos > last, "unexpected stop at block {block}");
            }
            assert_eq!(b.status.positions[1], 0);
            last = pos;
        }
        assert_eq!(last, 0);
        assert_eq!(m.decks[0].platter.residue, 0);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn a_jump_discards_unspent_motion_and_panel_rec_returns_to_zero() {
        let mut m = player();
        let mut b = Block::new();
        let mut c = Controls::new();
        c.decks[1].jog = -20;
        b.settings = c.decks;
        m.render(0, &mut b);
        assert_eq!(b.status.rows[1] >> 5, 127);
        c.decks[1].jump((1 << 39) + 12345);
        b.settings = c.decks;
        m.render(N, &mut b);
        assert_eq!(b.status.positions, [0, 12345]);
        c.focus = 1;
        c.apply(|b| b == fm1_controls::Button::Rec, |_| false, |_| 0);
        b.settings = c.decks;
        m.render(2 * N, &mut b);
        assert_eq!(b.status.positions, [0, 0]);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn midi_crossfader_isolates_each_deck_without_stopping_the_other() {
        let (mut pair, mut a, mut b) = (player(), player(), player());
        let mut mixed = Block::new();
        let mut solo = [Block::new(), Block::new()];
        let mut controls = Controls::new();
        let mut surface = crate::controller::Surface::mix_ultra();
        for (i, channel) in [0x91, 0x92].into_iter().enumerate() {
            assert!(surface.apply(&mut controls, mixed.status, [9, channel, 7, 127], 0));
            solo[i].settings[i].playing = true;
        }
        for (half, pos) in [0, 0, 127, 127, 64, 64].into_iter().enumerate() {
            assert!(surface.apply(&mut controls, mixed.status, [11, 0xb0, 0, pos], 0));
            let first = half as u64 * N;
            mixed.settings = controls.decks;
            pair.render(first, &mut mixed);
            a.render(first, &mut solo[0]);
            b.render(first, &mut solo[1]);
            assert_eq!(mixed.status.positions[0], mixed.status.positions[1]);
            // Let the 64-frame ramp finish before comparing each stop.
            if half % 2 == 1 {
                for (i, &sample) in mixed.pcm.as_flattened().iter().enumerate() {
                    let l = solo[0].pcm.as_flattened()[i];
                    let r = solo[1].pcm.as_flattened()[i];
                    assert_eq!(
                        sample,
                        match pos {
                            0 => l,
                            127 => r,
                            _ => l + r,
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn stopped_scrub_round_trips_through_zero_without_moving_the_partner() {
        let mut m = player();
        let mut b = Block::new();
        m.render(0, &mut b);
        assert_eq!(b.pcm, [[0; 2]; OUTPUT_FRAMES]);
        b.settings[0].scrub = -1;
        m.render(N, &mut b);
        assert_eq!(b.status.rows, [4095, 0]);
        b.settings[0].scrub = 1;
        m.render(2 * N, &mut b);
        assert_eq!(m.decks[0].position, 0);
        b.settings[0].scrub = 0;
        m.render(3 * N, &mut b);
        m.render(4 * N, &mut b);
        assert_eq!(b.pcm, [[0; 2]; OUTPUT_FRAMES]);
    }

    #[test]
    fn skipped_dma_halves_keep_the_old_speed_until_the_new_block() {
        let mut m = player();
        let mut b = Block::new();
        for s in &mut b.settings {
            s.playing = true;
        }
        let normal = step(b.settings[0]).cast_unsigned();
        m.render(0, &mut b);
        b.settings[1].nudge = 1;
        m.render(4 * N, &mut b);
        let push = step(b.settings[1]).cast_unsigned();
        assert!(push > normal);
        assert_eq!(m.decks[0].position, 5 * N * normal);
        assert_eq!(m.decks[1].position, N * (4 * normal + push));
        b.settings[1].nudge = 0;
        m.render(5 * N, &mut b);
        assert_eq!(
            m.decks[1].position - m.decks[0].position,
            N * (push - normal)
        );
        b.settings[1].playing = false;
        b.settings[1].cue = 1;
        m.render(7 * N, &mut b);
        assert_eq!(m.decks[1].position, 0);
        assert_eq!(m.decks[0].position, 8 * N * normal);
    }

    #[test]
    fn both_decks_at_full_gain_fit_q23_and_preserve_each_strip() {
        let (mut a, mut b, mut pair) = (player(), player(), player());
        let mut both = Block::new();
        for s in &mut both.settings {
            s.playing = true;
            s.gain = 100;
        }
        let mut left = Block::new();
        let mut right = Block::new();
        left.settings[0] = both.settings[0];
        right.settings[1] = both.settings[1];
        let mut peaks = [0; 2];
        for block in 0..400 {
            a.render(block * N, &mut left);
            b.render(block * N, &mut right);
            pair.render(block * N, &mut both);
            for (i, sample) in both.pcm.iter().flatten().enumerate() {
                let (frame, ch) = (i / 2, i % 2);
                assert_eq!(*sample, left.pcm[frame][ch] + right.pcm[frame][ch]);
                assert!(sample.unsigned_abs() < (1 << 23));
                peaks[ch] = peaks[ch].max(sample.unsigned_abs());
            }
        }
        assert!(peaks.into_iter().all(|peak| peak > 1 << 21));
        assert_ne!(left.pcm, right.pcm);
    }

    #[test]
    fn each_effect_changes_audio_and_returns_to_dry_without_seeking() {
        let (mut dry, mut effect) = (player(), player());
        let (mut reference, mut changed) = (Block::new(), Block::new());
        reference.settings[0].playing = true;
        changed.settings = reference.settings;
        let mut first = 0;
        for slot in 0..6 {
            let s = &mut changed.settings[0];
            match slot {
                0 => s.amount = -30,
                1 => {
                    s.channel = Channel::Reverb;
                    s.amount = 70;
                }
                _ => {
                    let fx = changed.fx.unit_mut(Route::A);
                    fx.enabled = true;
                    fx.beat = [Beat::Echo, Beat::Flanger, Beat::Slicer, Beat::Spiral][slot - 2];
                    fx.depth = 85;
                }
            }
            let mut audible = false;
            for _ in 0..180 {
                dry.render(first, &mut reference);
                effect.render(first, &mut changed);
                first += N;
                audible |= reference.pcm != changed.pcm;
                assert_eq!(reference.status.rows, changed.status.rows);
            }
            assert!(audible, "effect {slot}");
            changed.settings = reference.settings;
            changed.fx.enable(Route::A, false);
            for _ in 0..3 {
                dry.render(first, &mut reference);
                effect.render(first, &mut changed);
                first += N;
            }
            assert_eq!(reference.pcm, changed.pcm, "release {slot}");
        }
    }
}
