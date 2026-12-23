//! One random-access transport and two serial effect slots per record.
//! The DAC frame number is authoritative. Rejoining after a late block
//! skips the missing music on both decks, preserving their relative phase.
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
                banner: None,
                #[cfg(feature = "hercules")]
                rx: 0,
                #[cfg(feature = "hercules")]
                gaps: 0,
                #[cfg(feature = "hercules")]
                tx: 0,
            },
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
// Round up to 48,000 so even that tap fits native PCM16 history.
pub(crate) struct Storage {
    echo: [i16; 48000],
    room: [i32; REVERB_SAMPLES],
}
impl Storage {
    pub const fn new() -> Self {
        Self {
            echo: [0; 48000],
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

/// The wheel reports displacement in bursts. Treat each burst as travel
/// over three DMA halves (8.7 ms) so motion is audible between reports.
#[cfg(feature = "hercules")]
#[derive(Default)]
struct Platter {
    read: i32,
    pending: i64,
    blocks: u8,
    motor: i64,
}

#[cfg(feature = "hercules")]
impl Platter {
    fn motion(&mut self, jog: i32) -> (i64, i64) {
        // The desktop Mix Ultra mapping uses 248 ticks per turn. A 33 1/3
        // rpm turn takes 9/5 seconds, or (9/5)*(128/60) quarter notes.
        // Convert to Q32 beats and round once per quarter of a tick.
        const DEN: i64 = 5 * 60 * 248 * 4;
        const DISTANCE: i64 = ((1_i64 << 32) * 9 * 128 + DEN / 2) / DEN;
        let ticks = jog.wrapping_sub(self.read);
        if ticks != 0 {
            self.read = jog;
            self.pending += i64::from(ticks) * DISTANCE;
            self.blocks = 3;
        }
        if self.blocks == 0 {
            return (0, 0);
        }

        // Keep all undistributed motion for subsequent blocks. Apply the
        // remainder after the last sample in each block, so reversing by
        // the same tick count returns exactly to the original location.
        let distance = self.pending / i64::from(self.blocks);
        self.pending -= distance;
        self.blocks -= 1;
        let frames = i64::try_from(OUTPUT_FRAMES).expect("128 frames");
        (distance / frames, distance % frames)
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
    fn new(store: &'static mut Storage) -> Self {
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
            echo: Delay::with_rate(&mut store.echo, fm1_audio::FRAME_RATE).expect("two beats"),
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

    #[allow(
        clippy::cast_possible_truncation,
        reason = "A half-scale Q23 peak has at most 23 magnitude bits."
    )]
    fn mix(&mut self, index: usize, s: Settings, gap: u64, out: &mut OutputBlock) {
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
        let (motion, correction) = {
            self.platter.motor = motor;
            self.platter.motion(s.jog)
        };
        #[cfg(not(feature = "hercules"))]
        let (motion, correction) = (0, 0);
        let delta = motor + motion;
        let mut samples = [I24::default(); OUTPUT_FRAMES];
        if delta != 0 {
            for sample in &mut samples {
                *sample = tracks::sample(index, self.position);
                self.position = self.position.wrapping_add_signed(delta);
            }
            self.last = samples[OUTPUT_FRAMES - 1];
            // Resume can land at a crest. Bring in the source across
            // 64 frames, leaving any active effect tails uninterrupted.
            if self.last_step == 0 {
                for (i, x) in (0..64).zip(&mut samples) {
                    *x = I24::new_unchecked((x.inner() * i) >> 6);
                }
            }
        } else if self.last_step != 0 {
            // Fade the last sample to silence without moving the stopped
            // platter. No signal enters the effects after this short ramp.
            for (i, x) in (0..64).rev().zip(&mut samples) {
                *x = I24::new_unchecked((self.last.inner() * i) >> 6);
            }
        }
        self.position = self.position.wrapping_add_signed(correction);
        self.last_step = delta;
        self.effects(s, start, delta, &mut samples);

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
}
impl Mixer {
    pub fn new(store: &'static mut [Storage; 2]) -> Self {
        Self {
            decks: store.each_mut().map(Deck::new),
            next: 0,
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
        for (i, d) in self.decks.iter_mut().enumerate() {
            d.mix(i, b.settings[i], gap, &mut b.pcm);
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
