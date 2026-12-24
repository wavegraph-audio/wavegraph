//! Two effect slots per strip. Built-in records track the DAC timeline.
//! USB strips advance only when CPU0 supplied a fresh PCM window.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Q23 audio, Q7 levels and bounded per-block increments. Record positions wrap explicitly."
)]

use crate::{
    Status,
    controls::{Beat, Channel, Controls, Settings},
    tracks,
};
use wavegraph_core::{Event, Process, ProcessContext, sample::I24};
use wavegraph_fm1_core::{AudioBlock, OUTPUT_FRAMES, OutputBlock, Render};
use wavegraph_fx::{
    Delay, DjFilter, Flanger, FlangerControls, Message, REVERB_SAMPLES, Reverb, Slicer,
    SlicerControls,
};
use wavegraph_lfo::PhaseControl;

const RATE: u32 = 44118;
type Mono = [I24; OUTPUT_FRAMES];

/// CPU0 writes settings before handing the block to CPU1. The matching
/// position, VU peaks, and audio travel back in the same owned block.
pub(crate) struct Block {
    pub settings: [Settings; 2],
    pub status: Status,
    #[cfg(feature = "browser")]
    pub usb: [crate::stream::Window; 2],
    pcm: OutputBlock,
}

impl Block {
    pub const fn new() -> Self {
        Self {
            settings: Controls::new().decks,
            status: Status {
                rows: [0; 2],
                levels: [[0; 2]; 2],
                xruns: 0,
                render_us: 0,
                fps: 0,
                #[cfg(feature = "hercules")]
                positions: [0; 2],
                #[cfg(feature = "hercules")]
                link: crate::radio::LinkState::Off,
                #[cfg(feature = "hercules")]
                peer: None,
                #[cfg(feature = "hercules")]
                ticks: 0,
                #[cfg(feature = "hercules")]
                rx: 0,
                #[cfg(feature = "hercules")]
                gaps: 0,
                #[cfg(feature = "hercules")]
                tx: 0,
                #[cfg(feature = "browser")]
                midi: [[0; 3]; 3],
                #[cfg(feature = "browser")]
                splash: None,
                #[cfg(feature = "browser")]
                usb_fault: [0; 32],
                #[cfg(feature = "browser")]
                starvation: 0,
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

// The slowest playing deck is 128 * (1 - .08 - .04) BPM. At 24 MHz / 544,
// a two-beat echo needs ceil(2 * 60 * 24000000 / (544 * 112.64)) frames.
// Keep a quarter beat at full rate for USB playback. With one extra
// interpolation tap, the two extensions cover 6000 * 4 = 24000 and
// 3001 * 16 = 48016 frames. Across both decks this frees 36000 bytes
// for the shared decoder buffers without shortening the two-beat tap.
#[cfg(feature = "browser")]
const NATIVE: usize = 6000;
#[cfg(not(feature = "browser"))]
const NATIVE: usize = 48000;
pub(crate) struct Storage {
    echo: [i16; NATIVE],
    #[cfg(feature = "browser")]
    mid: [u8; 6001],
    #[cfg(feature = "browser")]
    long: [u8; 3002],
    room: [i32; REVERB_SAMPLES],
}
impl Storage {
    pub const fn new() -> Self {
        Self {
            echo: [0; NATIVE],
            #[cfg(feature = "browser")]
            mid: [0; 6001],
            #[cfg(feature = "browser")]
            long: [0; 3002],
            room: [0; REVERB_SAMPLES],
        }
    }
}

struct Deck {
    position: u64,
    #[cfg(feature = "hercules")]
    platter: Platter,
    last_step: i64,
    cue: u8,
    gain: i32,
    last: I24,
    filter: DjFilter<RATE>,
    cutoff: i8,
    room: Reverb<'static>,
    room_gain: i32,
    echo: Delay<'static>,
    echo_gain: i32,
    flange: Flanger,
    gate: Slicer,
    gated: bool,
    peaks: [u8; 2],
}

/// Wheel position arrives in quarter ticks. Keep the unplayed distance
/// in Q32 beats and the associated time in DAC frames. A delayed packet
/// can change our speed estimate but must never change the final cue.
#[cfg(feature = "hercules")]
#[derive(Default)]
struct Platter {
    read: i32,
    stamp: Option<u16>,
    age: u16,
    pending: i64,
    frames: u16,
    previous: i64,
    residue: i64,
    motor: i64,
}

#[cfg(feature = "hercules")]
impl Platter {
    fn motion(&mut self, s: Settings) -> i64 {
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

/// One Q32 turn per quarter note. A signed speed of 1000 is unity.
/// Multiplying by 544/24000000 seconds per frame converts turns per
/// second to turns per frame. Round only once, before applying direction.
fn step(s: Settings) -> i64 {
    let speed = if s.scrub != 0 {
        1250 * i64::from(s.scrub)
    } else if s.playing {
        #[cfg(feature = "hercules")]
        if s.hold {
            return 0;
        }
        let bend = 40 * i64::from(s.nudge);
        // Bound simultaneous panel and rim nudges by the echo history.
        #[cfg(feature = "hercules")]
        let bend = (bend + i64::from(s.bend)).clamp(-40, 40);
        1000 + i64::from(s.pitch) + bend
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

/// The effect nodes return only wet audio. Ramp by 2/128 per frame,
/// so even a full-depth punch out is dry within half a block.
fn send(
    fx: &mut impl Process<Message, I24>,
    samples: &mut Mono,
    gain: &mut i32,
    target: i32,
    trim: i32,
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
        *sample = I24::from_pcm_i32(sample.inner() + ((tail.inner() * *gain) >> 7) * trim);
    }
}

impl Deck {
    fn play_motor(&mut self, index: usize, motor: i64, samples: &mut Mono) {
        for sample in samples {
            *sample = tracks::sample(index, self.position);
            self.position = self.position.wrapping_add_signed(motor);
        }
    }

    fn new(store: &'static mut Storage) -> Self {
        let echo = Delay::with_rate(&mut store.echo, fm1_audio::FRAME_RATE).expect("native line");
        #[cfg(feature = "browser")]
        let echo = echo
            .with_long_taps(&mut store.mid, &mut store.long)
            .expect("two beats");
        let mut flange = Flanger::new(RATE).expect("positive rate");
        flange.bypass();
        Self {
            position: 0,
            #[cfg(feature = "hercules")]
            platter: Platter::default(),
            last_step: 0,
            cue: 0,
            gain: 0,
            last: I24::default(),
            filter: DjFilter::default(),
            cutoff: 0,
            room: Reverb::new(&mut store.room),
            room_gain: 0,
            echo,
            echo_gain: 0,
            flange,
            gate: Slicer::new(RATE).expect("positive rate"),
            gated: false,
            peaks: [0; 2],
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Keep the low 32 bits of a wrapping LFO phase. Filter values are within -64..=64."
    )]
    fn effects(&mut self, s: Settings, start: u64, delta: i64, samples: &mut Mono) {
        let cutoff = if s.channel == Channel::Filter {
            (i16::from(s.amount) * 64 / 50) as i8
        } else {
            0
        };
        if self.cutoff != cutoff {
            self.filter.set(cutoff);
            self.cutoff = cutoff;
        }
        self.filter.process(samples);

        // Match the desktop rack's fourfold return trim for this small room.
        let room = if s.channel == Channel::Reverb {
            level(s.amount.unsigned_abs())
        } else {
            0
        };
        if room != 0 || self.room_gain != 0 {
            send(&mut self.room, samples, &mut self.room_gain, room, 4);
            if room == 0 {
                self.room.clear();
            }
        }

        // One cycle is 2^division / 8 beats. The record head and LFO
        // share the same origin, even during a reverse scrub. Echo spacing
        // is the positive number of frames needed to traverse that cycle.
        let selected = (s.enabled && s.depth != 0).then_some(s.beat);
        let depth = level(s.depth);
        let period = 1_u64 << (29 + s.division);
        let echo = if selected == Some(Beat::Echo) {
            depth
        } else {
            0
        };
        // A wheel gesture may approach zero speed. Keep the delay on
        // the motor tempo, retaining its last tap while the motor stops.
        #[cfg(feature = "hercules")]
        let motor = self.platter.motor;
        #[cfg(not(feature = "hercules"))]
        let motor = delta;
        if echo != 0 && motor != 0 {
            let speed = motor.unsigned_abs();
            self.echo.set_time((period + speed / 2) / speed);
        }
        if echo != 0 || self.echo_gain != 0 {
            send(&mut self.echo, samples, &mut self.echo_gain, echo, 1);
            if echo == 0 {
                self.echo.clear();
            }
        }

        let phase = PhaseControl {
            increment: ((delta * 8) >> s.division).cast_unsigned() as u32,
            phase: Some((start.wrapping_mul(8) >> s.division) as u32),
        };
        if selected == Some(Beat::Flanger) {
            self.flange.set_controls(FlangerControls {
                mix: (depth / 2).unsigned_abs() as u8,
                ..FlangerControls::INITIAL
            });
            self.flange.set_phase(phase);
        } else {
            self.flange.bypass();
        }
        if !self.flange.is_dry() {
            for x in &mut *samples {
                *x = self.flange.tick(*x);
            }
        }
        let enabled = selected == Some(Beat::Slicer);
        if enabled || self.gated {
            self.gate.set_controls(SlicerControls {
                enabled,
                depth: depth.unsigned_abs() as u8,
            });
            self.gate.set_phase(phase);
            self.gate.process_in_place(samples);
            self.gated = enabled;
        }
    }

    fn mix(
        &mut self,
        index: usize,
        s: Settings,
        gap: u64,
        #[cfg(feature = "browser")] window: &crate::stream::Window,
        out: &mut OutputBlock,
    ) {
        #[cfg(feature = "browser")]
        if cfg!(target_os = "none") || s.usb {
            // Retire the old returns once. Otherwise removing the drive
            // could unfreeze a delay from before the load.
            if self.cue != s.cue {
                self.cue = s.cue;
                self.filter = DjFilter::default();
                self.cutoff = 0;
                if self.room_gain != 0 {
                    self.room.clear();
                    self.room_gain = 0;
                }
                if self.echo_gain != 0 {
                    self.echo.clear();
                    self.echo_gain = 0;
                }
                self.flange.bypass();
                self.gate = Slicer::new(RATE).expect("positive rate");
                self.gated = false;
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
                return;
            }

            // The reader has already advanced by the PCM copied for this
            // job. Freeze the beat clock on pause or starvation. Do not
            // consume another block to compensate for a missed DAC slot.
            let motor = if window.active() { step(s) } else { 0 };
            let start = self.position;
            self.platter.motor = motor;
            self.position = start.wrapping_add_signed(motor * 128);
            let mut samples = [I24::default(); OUTPUT_FRAMES];
            window.render(&mut samples);
            self.finish(index, s, start, window.active(), &mut samples, out);
            return;
        }

        // A cue supersedes the elapsed time. Only the motor runs during
        // skipped DAC frames. Extrapolating the last wheel velocity here
        // would spend the same finite displacement twice.
        if self.cue != s.cue {
            #[cfg(not(feature = "hercules"))]
            {
                self.position = 0;
            }
            #[cfg(feature = "hercules")]
            {
                self.position = s.seek;
                self.platter = Platter::default();
            }
            self.cue = s.cue;
        } else {
            #[cfg(feature = "hercules")]
            let previous = self.platter.motor;
            #[cfg(not(feature = "hercules"))]
            let previous = self.last_step;
            self.position = self
                .position
                .wrapping_add(gap.wrapping_mul(previous.cast_unsigned()));
        }
        let start = self.position;
        let motor = step(s);
        #[cfg(feature = "hercules")]
        let (previous, current) = {
            self.platter.motor = motor;
            let current = self.platter.motion(s);
            let prior = core::mem::replace(&mut self.platter.previous, current);
            (prior, current)
        };
        #[cfg(not(feature = "hercules"))]
        let (previous, current) = (0_i64, 0_i64);

        // A block contains N = 128 frames. Linearly blend the previous
        // and current travel over N steps. This is a moving average of
        // the wheel velocity. It adds about 1.45 ms of group delay and
        // never smooths the motor, which also drives the beat effects.
        let moving = motor != 0 || previous != 0 || current != 0;
        let mut samples = [I24::default(); OUTPUT_FRAMES];
        if moving {
            #[cfg(feature = "hercules")]
            if previous != 0 || current != 0 {
                // At sample i the interpolated travel per frame is
                // ((N - i)*previous + i*current) / N^2, for i = 1..N.
                // Each report gets a total weight of one over the two
                // ramps. Carry the low 14 bits even on a reverse stroke.
                let mut numerator = previous.wrapping_mul(128);
                let slope = current.wrapping_sub(previous);
                for sample in &mut samples {
                    *sample = tracks::sample(index, self.position);
                    numerator = numerator.wrapping_add(slope);
                    let total = numerator.wrapping_add(self.platter.residue);
                    self.platter.residue = total & 16383;
                    self.position = self.position.wrapping_add_signed(motor + (total >> 14));
                }
            } else {
                self.play_motor(index, motor, &mut samples);
            }
            #[cfg(not(feature = "hercules"))]
            self.play_motor(index, motor, &mut samples);
        }
        self.finish(index, s, start, moving, &mut samples, out);
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "The peak meter is clamped to one byte."
    )]
    fn finish(
        &mut self,
        index: usize,
        s: Settings,
        start: u64,
        moving: bool,
        samples: &mut Mono,
        out: &mut OutputBlock,
    ) {
        if moving {
            self.last = samples[OUTPUT_FRAMES - 1];
            // Resume can land at a crest. Bring in the source across
            // 64 frames, leaving any active effect tails uninterrupted.
            if self.last_step == 0 {
                for (i, x) in (0..64).zip(samples.iter_mut()) {
                    *x = I24::new_unchecked((x.inner() * i) >> 6);
                }
            }
        } else if self.last_step != 0 {
            // Fade the last sample to silence without moving the stopped
            // platter. No signal enters the effects after this short ramp.
            for (i, x) in (0..64).rev().zip(samples.iter_mut()) {
                *x = I24::new_unchecked((self.last.inner() * i) >> 6);
            }
        }
        // Beat effects follow the signed mean velocity of this block.
        let delta = self.position.wrapping_sub(start).cast_signed() / 128;
        self.last_step = if moving && delta == 0 { 1 } else { delta };
        self.effects(s, start, delta, samples);

        // Each strip can reach half scale. Give the opposite channel
        // 7/8 of the signal for slight separation, keeping the kick near
        // center. Even two full-scale returns sum below the DAC rails.
        let target = level(s.gain);
        // Apply both gains before the ramp, with one half-LSB of rounding.
        #[cfg(feature = "hercules")]
        let target = (target * i32::from(s.cross) + 64) >> 7;
        let mut peak = 0;
        for (x, frame) in samples.iter().zip(out) {
            self.gain += (target - self.gain).clamp(-2, 2);
            let direct = (x.inner() * self.gain) >> 8;
            frame[index] += direct;
            frame[1 - index] += (direct * 7) >> 3;
            peak = peak.max(direct.unsigned_abs());
        }
        // Map the strip's 2^22 maximum to 255 and decay over about 1/4 s.
        let direct = (peak >> 14).min(255) as u8;
        self.peaks[index] = direct.max(self.peaks[index].saturating_sub(3));
        self.peaks[1 - index] = (direct / 8 * 7).max(self.peaks[1 - index].saturating_sub(3));
    }
}

pub(crate) struct Mixer {
    decks: [Deck; 2],
    next: u64,
    #[cfg(feature = "browser")]
    starting: bool,
}
impl Mixer {
    pub fn new(store: &'static mut [Storage; 2]) -> Self {
        Self {
            decks: store.each_mut().map(Deck::new),
            next: 0,
            #[cfg(feature = "browser")]
            starting: cfg!(target_os = "none"),
        }
    }
}
impl Render for Mixer {
    type Block = Block;
    fn render(&mut self, first_frame: u64, b: &mut Block) {
        let before = fm1::time::cycles();
        let gap = first_frame.wrapping_sub(self.next);
        self.next = first_frame.wrapping_add(OUTPUT_FRAMES as u64);
        b.pcm.fill([0; 2]);
        #[cfg(feature = "browser")]
        {
            // The DAC timeline skips a late block without replaying the
            // intro. A live deck always wins and cannot restart it.
            let block = first_frame / OUTPUT_FRAMES as u64;
            self.starting &= block < 350
                && b.settings.iter().all(|d| {
                    d.usb_audio == crate::stream::State::Empty
                        && !d.playing
                        && !d.hold
                        && d.jog == 0
                        && d.scrub == 0
                        && d.cue == 0
                });
            b.status.splash = None;
            b.status.starvation = 0;
            if self.starting {
                let key = u16::try_from(block).expect("startup key");
                tracks::scratch(key, &mut b.pcm);
                b.status.splash = Some(key);
                b.status.render_us = fm1::time::cycles().wrapping_sub(before).div_ceil(24);
                return;
            }
        }
        for (i, d) in self.decks.iter_mut().enumerate() {
            #[cfg(feature = "browser")]
            {
                b.status.elapsed[i] = b.usb[i].seconds;
                b.status.starvation += u32::from(b.usb[i].starved);
            }
            d.mix(
                i,
                b.settings[i],
                gap,
                #[cfg(feature = "browser")]
                &b.usb[i],
                &mut b.pcm,
            );
            // Five fractional bits resolve 32 rows per beat. Seven more
            // bits count the 128 beats before the record loops.
            b.status.rows[i] = u16::try_from((d.position >> 27) & 4095).expect("12-bit row");
            b.status.levels[i] = d.peaks;
            #[cfg(feature = "hercules")]
            {
                b.status.positions[i] = d.position & ((1 << 39) - 1);
            }
        }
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
        m.starting = true;
        let mut peak = 0;
        for half in 0..350 {
            m.render(half * N, &mut b);
            assert_eq!(b.status.splash.map(u64::from), Some(half));
            assert_eq!(b.status.positions, [0, 0]);
            for frame in b.pcm {
                peak = peak.max(frame[0].unsigned_abs());
                assert_eq!(frame[0], frame[1]);
            }
        }
        assert!((1..=1_572_864).contains(&peak));
        m.render(350 * N, &mut b);
        assert_eq!(b.status.splash, None);
        assert_eq!(b.pcm, [[0; 2]; OUTPUT_FRAMES]);

        let mut m = player();
        m.starting = true;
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
        Mixer::new(Box::leak(Box::new([Storage::new(), Storage::new()])))
    }

    #[cfg(feature = "hercules")]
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

    #[cfg(feature = "hercules")]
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

    #[cfg(feature = "hercules")]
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

    #[cfg(feature = "hercules")]
    #[test]
    fn midi_crossfader_isolates_each_deck_without_stopping_the_other() {
        let (mut pair, mut a, mut b) = (player(), player(), player());
        let mut mixed = Block::new();
        let mut solo = [Block::new(), Block::new()];
        let mut controls = Controls::new();
        let mut surface = crate::hercules::Surface::default();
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
        for slot in 0..5 {
            let s = &mut changed.settings[0];
            match slot {
                0 => s.amount = -30,
                1 => {
                    s.channel = Channel::Reverb;
                    s.amount = 70;
                }
                _ => {
                    s.enabled = true;
                    s.beat = [Beat::Echo, Beat::Flanger, Beat::Slicer][slot - 2];
                    s.depth = 85;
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
            for _ in 0..3 {
                dry.render(first, &mut reference);
                effect.render(first, &mut changed);
                first += N;
            }
            assert_eq!(reference.pcm, changed.pcm, "release {slot}");
        }
    }
}
