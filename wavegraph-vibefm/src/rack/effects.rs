//! Post-voice strip processing and two shared post-fader returns.
//! Preserve the dry mixer's one-bit pad. Fold the sends to mono once
//! per frame and keep the dry speakers separate through the master bus.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "The sum of two Q23 samples fits i32 and fader indices are bounded"
)]
use super::SPAN;
use crate::performance::{Bank, Performance, Strip, beats};
use wavegraph_core::{
    Event, Process, ProcessContext,
    sample::{FromSample, I24},
};
use wavegraph_fx::{
    BeatClock, ChannelMixer, Delay, Dynamics, EqControls, MasterBus, MasterControls, Message,
    MixerMessage, ModulationControls, Phaser, REVERB_SAMPLES, Reverb, Saturator, SaturatorControls,
    ThreeBandEq,
};
use wavegraph_lfo::{Lfo, Shape};

pub(crate) type Mixer = ChannelMixer<4, 3>;

// Two seconds at 96 kHz covers a whole beat down to 30 BPM.
// Keep both histories out of Rack construction and the Wasm stack.
pub(crate) struct Memory {
    echo: [i16; 192_000],
    room: [i32; REVERB_SAMPLES],
}

impl Memory {
    pub(crate) const EMPTY: Self = Self {
        echo: [0; 192_000],
        room: [0; REVERB_SAMPLES],
    };
}

struct Returns<'a> {
    room: Reverb<'a>,
    echo: Delay<'a>,
    room_live: bool,
    echo_live: bool,
}

fn control(node: &mut impl Process<Message, I24>, message: Message) {
    node.process(&mut ProcessContext {
        frames: 0,
        inputs: &[],
        outputs: &mut [],
        events: &[Event {
            frame: 0,
            port: 0,
            message,
        }],
        emit: &mut Err,
    });
}

fn wet(node: &mut impl Process<Message, I24>, input: &[I24], output: &mut [I24]) {
    assert_eq!(input.len(), output.len());
    node.process(&mut ProcessContext {
        frames: output.len(),
        inputs: &[input],
        outputs: &mut [output],
        events: &[],
        emit: &mut Err,
    });
}

impl Returns<'_> {
    fn clear(&mut self) {
        self.room.clear();
        self.echo.clear();
        self.room_live = false;
        self.echo_live = false;
    }

    fn update(&mut self, patch: &Performance, bpm: u16) {
        let room = patch.get(0, Bank::Room);
        let echo = patch.get(0, Bank::Echo);
        control(&mut self.room, Message::Decay(room.values[0]));
        control(&mut self.room, Message::Wet(room.values[1]));
        let [division, feedback, level, spiral] = echo.values;
        control(&mut self.echo, Message::Spiral(spiral != 0));
        control(
            &mut self.echo,
            Message::BeatTime(BeatClock {
                beats: beats(division),
                bpm,
            }),
        );
        control(&mut self.echo, Message::Feedback(feedback));
        control(&mut self.echo, Message::Wet(level));
        if !room.on {
            self.room.clear();
            self.room_live = false;
        }
        if !echo.on {
            self.echo.clear();
            self.echo_live = false;
        }
    }
}

fn signed(value: u8, zero: i8) -> i8 {
    i8::try_from(value).expect("dB fader") - zero
}

fn bands(strip: Strip) -> [i8; 3] {
    core::array::from_fn(|i| signed(strip.values[i], 12))
}

#[derive(Clone, Copy)]
struct Chain {
    eq: ThreeBandEq,
    drive: Saturator,
    phase: Phaser,
}

impl Chain {
    fn new(hz: u32) -> Self {
        Self {
            eq: ThreeBandEq::new(hz).expect("host rate"),
            drive: Saturator::new(),
            phase: Phaser::new(hz).expect("host rate"),
        }
    }

    fn update(&mut self, patch: &Performance, ch: usize) {
        let eq = patch.get(ch, Bank::Eq);
        self.eq.set_controls(EqControls {
            db: bands(eq),
            enabled: eq.on,
        });
        let distortion = patch.get(ch, Bank::Drive);
        let [drive, mix, level, shape] = distortion.values;
        self.drive.set_controls(SaturatorControls {
            drive,
            mix,
            level,
            shape,
            enabled: distortion.on,
        });
        let phaser = patch.get(ch, Bank::Phase);
        let [rate, depth, feedback, mix] = phaser.values;
        self.phase.set_controls(ModulationControls {
            rate,
            depth,
            feedback,
            mix,
            enabled: phaser.on,
        });
    }

    fn process(&mut self, audio: &mut [I24], enabled: [bool; 3]) {
        if enabled[0] {
            for sample in &mut *audio {
                *sample = self.eq.tick(*sample);
            }
        }
        if enabled[1] {
            self.drive.process_in_place(audio);
        }
        if enabled[2] {
            self.phase.process_in_place(audio);
        }
    }
}

struct Channel {
    speakers: [Chain; 2],
    motion: Lfo,
    pickup: MasterBus,
    running: [bool; 3],
    tail: [usize; 3],
}

impl Channel {
    fn new(rate: f32, hz: u32) -> Self {
        // The bank averages all six strings even for a single pluck.
        // Raise quiet notes by 9 dB, then compress the stronger attacks.
        // A -7 dBFS ceiling limits four aligned strips after the mixer's
        // one-bit pad to 4 * 10^(-7/20) / 2 = 0.8934 before other FX.
        let mut pickup = MasterBus::new(hz).expect("host rate");
        pickup.edit(MasterControls::Dynamics(Some(Dynamics {
            threshold_db: -18,
            ratio_x2: 4,
            makeup_db: 9,
            ceiling_db: -7,
        })));
        Self {
            speakers: [Chain::new(hz); 2],
            pickup,
            motion: Lfo::new(rate).expect("host rate"),
            running: [false; 3],
            tail: [0; 3],
        }
    }

    fn update(&mut self, patch: &Performance, ch: usize) {
        for chain in &mut self.speakers {
            chain.update(patch, ch);
        }
        for (i, bank) in [Bank::Eq, Bank::Drive, Bank::Phase].into_iter().enumerate() {
            let on = patch.get(ch, bank).on;
            if self.running[i] && !on {
                // Give the shared insert time to ramp back to dry.
                self.tail[i] = 128;
            }
            self.running[i] = on;
        }
        let [shape, speed, _, _] = patch.get(ch, Bank::Lfo).values;
        self.motion.shape =
            [Shape::Sine, Shape::Triangle, Shape::Saw, Shape::Square][usize::from(shape)];
        self.motion.set_frequency(f32::from(speed + 1) * 0.1);
    }

    /// Return whether the second speaker has distinct data. Balance only
    /// attenuates the opposite side, so center is a bit-exact pass-through.
    fn process(
        &mut self,
        left: &mut [I24],
        right: &mut [I24],
        stereo: bool,
        send: Strip,
        lfo: Strip,
    ) -> bool {
        assert_eq!(left.len(), right.len());
        let active = core::array::from_fn(|i| self.running[i] || self.tail[i] != 0);
        for tail in &mut self.tail {
            *tail = tail.saturating_sub(left.len());
        }
        self.speakers[0].process(left, active);
        if stereo {
            self.speakers[1].process(right, active);
        }
        let pan = if send.on {
            f32::from(send.values[2]) / 64. - 1.
        } else {
            0.
        };
        let trim = if send.on {
            f32::from(send.values[3]) / 128.
        } else {
            1.
        };
        let auto_pan = lfo.on && lfo.values[3] == 1;
        let split = stereo || pan != 0. || auto_pan;
        if !lfo.on && pan == 0. && trim == 1. {
            return stereo;
        }
        let depth = f32::from(lfo.values[2]) * 0.01;
        for (l, r) in left.iter_mut().zip(right) {
            let mut balance = pan;
            let mut gain = trim;
            if lfo.on {
                let wave = self.motion.tick(1).expect("one frame").message;
                if auto_pan {
                    balance = (balance + wave * depth).clamp(-1., 1.);
                } else {
                    gain *= 1. - depth * (1. - wave) * 0.5;
                }
            }
            let a = f32::from_sample(*l);
            let b = if stereo { f32::from_sample(*r) } else { a };
            *l = I24::from_sample(a * gain * (1. - balance.max(0.)));
            if split {
                *r = I24::from_sample(b * gain * (1. + balance.min(0.)));
            }
        }
        split
    }
}

pub(crate) struct Effects<'a> {
    rate: f32,
    hz: u32,
    channels: [Channel; 4],
    returns: Option<Returns<'a>>,
    master: MasterBus,
    patch: Performance,
    bpm: u16,
}

impl<'a> Effects<'a> {
    pub(super) fn new(rate: f32, hz: u32) -> Self {
        Self {
            rate,
            hz,
            channels: core::array::from_fn(|_| Channel::new(rate, hz)),
            returns: None,
            master: MasterBus::new(hz).expect("host rate"),
            patch: Performance::new(),
            bpm: 120,
        }
    }

    pub(super) fn attach(&mut self, memory: &'a mut Memory) {
        memory.echo.fill(0);
        memory.room.fill(0);
        let mut returns = Returns {
            room: Reverb::new(&mut memory.room),
            echo: Delay::new(&mut memory.echo, self.hz).expect("echo storage"),
            room_live: false,
            echo_live: false,
        };
        returns.update(&self.patch, self.bpm);
        self.returns = Some(returns);
    }

    pub(super) fn reset(&mut self, ch: usize) {
        self.channels[ch] = Channel::new(self.rate, self.hz);
        self.channels[ch].update(&self.patch, ch);
    }

    pub(super) fn stop(&mut self) {
        if let Some(returns) = &mut self.returns {
            returns.clear();
        }
        for ch in 0..4 {
            self.reset(ch);
        }
        self.master = MasterBus::new(self.hz).expect("host rate");
        self.update_master();
    }

    fn update_master(&mut self) {
        let eq = self.patch.get(0, Bank::Master);
        let glue = self.patch.get(0, Bank::Glue);
        if !eq.on && !glue.on {
            // The dry fast path will not tick a pending ramp back to unity.
            // Discard both histories so the next enable starts flat.
            self.master = MasterBus::new(self.hz).expect("host rate");
            return;
        }
        self.master
            .edit(MasterControls::Eq(eq.on.then(|| bands(eq))));
        let [threshold, ratio, makeup, ceiling] = glue.values;
        self.master
            .edit(MasterControls::Dynamics(glue.on.then(|| Dynamics {
                threshold_db: signed(threshold, 36),
                ratio_x2: ratio + 2,
                makeup_db: makeup,
                ceiling_db: signed(ceiling, 12),
            })));
    }

    pub(crate) fn update(&mut self, patch: Performance, bpm: u16, mixer: &mut Mixer) {
        let changed = |bank| patch.get(0, bank) != self.patch.get(0, bank);
        if (bpm != self.bpm || changed(Bank::Echo) || changed(Bank::Room))
            && let Some(returns) = &mut self.returns
        {
            returns.update(&patch, bpm);
        }
        self.bpm = bpm;
        if self.patch == patch {
            return;
        }
        let master = changed(Bank::Master) || changed(Bank::Glue);
        for (ch, channel) in self.channels.iter_mut().enumerate() {
            if [Bank::Eq, Bank::Drive, Bank::Phase, Bank::Lfo]
                .iter()
                .any(|&bank| patch.get(ch, bank) != self.patch.get(ch, bank))
            {
                channel.update(&patch, ch);
            }
            let sends = patch.get(ch, Bank::Send);
            let track = u8::try_from(ch).expect("strip index");
            for send in 0..2 {
                let level = if sends.on {
                    sends.values[usize::from(send)]
                } else {
                    0
                };
                mixer.control(MixerMessage::SendTo { track, send, level });
            }
        }
        self.patch = patch;
        if master {
            self.update_master();
        }
    }

    pub(super) fn guitar(&mut self, ch: usize, samples: &mut [I24]) {
        if self.patch.guitar_comp[ch] {
            let pickup = &mut self.channels[ch].pickup;
            for sample in samples {
                *sample = pickup.process_sample(sample.inner());
            }
        }
    }

    pub(super) fn insert(&mut self, ch: usize, l: &mut [I24], r: &mut [I24], stereo: bool) -> bool {
        self.channels[ch].process(
            l,
            r,
            stereo,
            self.patch.get(ch, Bank::Send),
            self.patch.get(ch, Bank::Lfo),
        )
    }

    pub(super) fn mix(
        &mut self,
        mixer: &mut Mixer,
        left: &[&[I24]; 4],
        right: Option<&[&[I24]; 4]>,
        l: &mut [f32],
        r: &mut [f32],
    ) {
        let n = l.len();
        assert_eq!(n, r.len());
        let mut a = Bus::new(mixer, left, n);
        let b = if let Some(inputs) = right {
            let other = Bus::new(mixer, inputs, n);
            for i in 0..n {
                a.room[i] = average(a.room[i], other.room[i]);
                a.echo[i] = average(a.echo[i], other.echo[i]);
            }
            other.dry
        } else {
            a.dry
        };
        let mut room = [I24::SILENCE; SPAN];
        let mut echo = [I24::SILENCE; SPAN];
        if let Some(returns) = &mut self.returns {
            // After the first nonzero send the processor owns the tail.
            // A muted track cannot excite it but the room keeps ringing.
            returns.room_live |=
                self.patch.get(0, Bank::Room).on && a.room[..n].iter().any(|s| s.inner() != 0);
            returns.echo_live |=
                self.patch.get(0, Bank::Echo).on && a.echo[..n].iter().any(|s| s.inner() != 0);
            if returns.room_live {
                wet(&mut returns.room, &a.room[..n], &mut room[..n]);
            }
            if returns.echo_live {
                wet(&mut returns.echo, &a.echo[..n], &mut echo[..n]);
            }
        }
        let master = self.patch.get(0, Bank::Master).on || self.patch.get(0, Bank::Glue).on;
        for i in 0..n {
            let center = (room[i].inner() + echo[i].inner()) >> 1;
            let pair = if master {
                self.master
                    .process_stereo(center, a.dry[i].inner(), b[i].inner())
            } else if center != 0 {
                [a.dry[i], b[i]].map(|s| I24::from_pcm_i32(s.inner() + center))
            } else {
                [a.dry[i], b[i]]
            };
            l[i] = f32::from_sample(pair[0]);
            r[i] = f32::from_sample(pair[1]);
        }
    }
}

fn average(l: I24, r: I24) -> I24 {
    I24::from_pcm_i32((l.inner() + r.inner()) >> 1)
}

struct Bus {
    dry: [I24; SPAN],
    room: [I24; SPAN],
    echo: [I24; SPAN],
}

impl Bus {
    fn new(mixer: &mut Mixer, inputs: &[&[I24]; 4], frames: usize) -> Self {
        let mut bus = Self {
            dry: [I24::SILENCE; SPAN],
            room: [I24::SILENCE; SPAN],
            echo: [I24::SILENCE; SPAN],
        };
        mixer.process(&mut ProcessContext {
            frames,
            inputs,
            outputs: &mut [
                &mut bus.dry[..frames],
                &mut bus.room[..frames],
                &mut bus.echo[..frames],
            ],
            events: &[],
            emit: &mut Err,
        });
        bus
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_insert_preserves_each_speaker_and_pan_can_split_a_mono_track() {
        let mut fx = Effects::new(48_000., 48_000);
        let mut mixer = Mixer::new();
        let mut patch = Performance::new();
        let a = I24::from_pcm_i32(1 << 20);
        let b = I24::from_pcm_i32(-(1 << 18));
        let mut l = [a; SPAN];
        let mut r = [b; SPAN];
        assert!(fx.insert(0, &mut l, &mut r, true));
        assert_eq!((l, r), ([a; SPAN], [b; SPAN]));
        patch.edit(0, Bank::Send).values[2] = 128;
        fx.update(patch, 120, &mut mixer);
        assert!(fx.insert(0, &mut l, &mut r, false));
        assert_eq!(l, [I24::SILENCE; SPAN]);
        assert_eq!(r, [a; SPAN]);
        assert!(!fx.insert(1, &mut r, &mut l, false));
        assert_eq!(r, [a; SPAN]);
    }

    #[test]
    fn guitar_lifts_quiet_picks_caps_attacks_and_bypasses_cleanly() {
        let mut fx = Effects::new(48_000., 48_000);
        let quiet = I24::from_pcm_i32(1 << 15);
        let mut audio = [quiet; SPAN];
        fx.guitar(0, &mut audio);
        assert!(audio[127].inner() > 2 * quiet.inner());
        audio.fill(I24::from_pcm_i32(8_388_607));
        fx.guitar(0, &mut audio);
        assert!(audio.iter().all(|s| s.inner().unsigned_abs() < 3_750_000));
        fx.patch.guitar_comp[0] = false;
        audio.fill(quiet);
        fx.guitar(0, &mut audio);
        assert_eq!(audio, [quiet; SPAN]);
    }

    #[test]
    fn muted_input_cannot_feed_echo_but_a_previous_send_rings_out() {
        let mut memory = Memory::EMPTY;
        let mut fx = Effects::new(3200., 3200);
        fx.attach(&mut memory);
        let mut mixer = Mixer::new().with_dry_headroom(1);
        let mut patch = Performance::new();
        patch.edit(0, Bank::Send).values[1] = 128;
        // A sixteenth of one beat at 120 BPM is 100 frames at 3200 Hz.
        patch.edit(0, Bank::Echo).values = [0, 0, 128, 0];
        fx.update(patch, 120, &mut mixer);
        let mut impulse = [I24::SILENCE; 64];
        impulse[0] = I24::from_pcm_i32(1 << 21);
        let zeros = [I24::SILENCE; 64];
        let inputs: [&[I24]; 4] = [&impulse, &zeros, &zeros, &zeros];
        let mut l = [0.; 64];
        let mut r = l;
        fx.mix(&mut mixer, &inputs, None, &mut l, &mut r);
        assert_ne!(l[0], 0.);
        mixer.control(MixerMessage::Level { track: 0, level: 0 });
        fx.mix(&mut mixer, &inputs, None, &mut l, &mut r);
        assert_eq!(l[0], 0.);
        assert_ne!(l[36], 0.);
        assert_eq!(l, r);
        fx.mix(&mut mixer, &inputs, None, &mut l, &mut r);
        assert_eq!(l, [0.; 64]);
        fx.stop();
        assert_eq!(fx.patch, patch);
    }
}
