//! Native rack objects for the desktop patch host.

mod insert;
pub(crate) mod settings;
mod strip;

use alloc::rc::Rc;
use core::{cell::Cell, fmt::Display, ops::Range, str::FromStr};

use strip::Strip;
#[cfg(test)]
use wavegraph_compiler::Node;
use wavegraph_compiler::NodeSpec;
use wavegraph_core::sample::I24;
use wavegraph_core::{Event, Port, Process, ProcessContext, midi::MidiMessage};
use wavegraph_fx::{
    BeatClock, BeatDivision, ChannelMixer, Delay, Dynamics, MasterBus, MasterControls,
    Message as FxMessage, MixerMessage, REVERB_SAMPLES, Reverb, StepPattern,
};

use crate::nodes::{Message, Transport};
use crate::rack::{DelayTime, Edit, EffectSettings, MixerSettings};

pub(crate) const MIXER_INPUTS: [&str; 4] = ["a", "b", "c", "d"];

pub(crate) fn spec(kind: &str) -> Option<NodeSpec> {
    let (inputs, outputs): (&[&str], &[&str]) = match kind {
        "strip" => (&["in", "key"], &["out"]),
        "strip4" => (&["in", "key", "key2", "key3", "key4"], &["out"]),
        "mixer4" => (&MIXER_INPUTS, &["dry", "reverb", "delay"]),
        "reverb" | "delay" => (&["in"], &["out"]),
        "master" => (&["dry", "reverb", "delay"], &["left", "right"]),
        _ => return None,
    };
    Some(NodeSpec { inputs, outputs })
}

// Keep the existing borrowed delay lines owned by the graph on its render thread.
pub(crate) enum EffectStorage {
    None,
    Reverb(Box<[i32; REVERB_SAMPLES]>),
    Delay(Vec<i16>),
    Master(Option<Rc<Cell<f32>>>),
    Strip(Option<crate::telemetry::InsertMeter>),
}

impl EffectStorage {
    pub(crate) fn new(kind: &str, observed: bool) -> Self {
        match kind {
            "reverb" => Self::Reverb(Box::new([0; REVERB_SAMPLES])),
            "delay" => Self::Delay(Vec::new()),
            "master" => Self::Master(observed.then(|| Rc::new(Cell::new(0.)))),
            "strip" | "strip4" => Self::Strip(observed.then(|| Rc::new(Cell::new([None; 2])))),
            _ => Self::None,
        }
    }
}

struct Options<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Options<'a> {
    fn take(&mut self, name: &str) -> Option<&'a str> {
        let index = self.0.iter().position(|(k, _)| *k == name)?;
        Some(self.0.swap_remove(index).1)
    }

    fn number<T>(&mut self, name: &str, default: T, min: T, max: T) -> Result<T, String>
    where
        T: FromStr + Display + PartialOrd,
    {
        let Some(raw) = self.take(name) else {
            return Ok(default);
        };
        raw.parse::<T>()
            .ok()
            .filter(|x| *x >= min && *x <= max)
            .ok_or_else(|| format!("{name} must be in {min}..={max}, got {raw}"))
    }

    fn switch(&mut self, name: &str, default: bool) -> Result<bool, String> {
        match self.take(name) {
            None => Ok(default),
            Some("on") => Ok(true),
            Some("off") => Ok(false),
            Some(value) => Err(format!("{name} must be on or off, got {value}")),
        }
    }

    fn pattern(&mut self, name: &str, default: StepPattern) -> Result<StepPattern, String> {
        let Some(text) = self.take(name) else {
            return Ok(default);
        };
        if text.len() != 16 || !text.bytes().all(|b| matches!(b, b'x' | b'.')) {
            return Err(format!("{name} needs 16 cells (x or .)"));
        }
        let bits = text.bytes().enumerate().fold(0u16, |bits, (i, cell)| {
            bits | (u16::from(cell == b'x') << i)
        });
        Ok(StepPattern::from_bits(bits))
    }

    fn division(&mut self) -> Result<BeatDivision, String> {
        let Some(text) = self.take("beats") else {
            return Ok(BeatDivision::DOTTED_EIGHTH);
        };
        let (fraction, unit) = text.split_once('/').unwrap_or((text, "1"));
        fraction
            .parse()
            .ok()
            .zip(unit.parse().ok())
            .and_then(|(a, b)| BeatDivision::from_ratio(a, b))
            .ok_or_else(|| format!("unsupported beat division {text}"))
    }
}

/// Apply one event without advancing the borrowed effect's audio history.
fn set<M: Copy, P: Process<M, I24>, const I: usize, const O: usize>(fx: &mut P, message: M) {
    fx.process(&mut ProcessContext {
        frames: 0,
        inputs: &[&[][..]; I],
        outputs: &mut core::array::from_fn::<_, O, _>(|_| &mut [][..]),
        events: &[Event {
            frame: 0,
            port: 0,
            message,
        }],
        emit: &mut Err,
    });
}

/// Rescale a seven-bit MIDI value, rounding to the closest output code.
#[allow(clippy::arithmetic_side_effects, reason = "127 × 255 + 63 fits in u16")]
fn cc_scale(value: u8, max: u8) -> u8 {
    let scaled = (u16::from(value.min(127)) * u16::from(max) + 63) / 127;
    u8::try_from(scaled).expect("scaled value is at most max")
}

fn eq_db(value: u8) -> i8 {
    cc_scale(value, 24).cast_signed().saturating_sub(12)
}

fn process<M, P: Process<M, I24>, const I: usize, const O: usize>(
    fx: &mut P,
    inputs: &[&[I24]],
    outputs: &mut [&mut [I24]],
    range: Range<usize>,
) {
    let inputs = inputs
        .first_chunk::<I>()
        .expect("validated effect input count");
    let outputs = outputs
        .first_chunk_mut::<O>()
        .expect("validated effect output count");
    fx.process(&mut ProcessContext {
        frames: range.len(),
        inputs: &inputs.map(|samples| &samples[range.clone()]),
        outputs: &mut outputs
            .each_mut()
            .map(|samples| &mut samples[range.clone()]),
        events: &[],
        emit: &mut Err,
    });
}

struct Mixer {
    dsp: ChannelMixer<4, 3>,
    levels: [u8; 4],
    enabled: [bool; 4],
    patterns: [StepPattern; 4],
    open: bool,
    transport: Transport,
    step: u8,
    elapsed: u64,
    ticks_per_frame: u64,
    ticks_per_step: u64,
    gate: Option<u8>,
}

impl Mixer {
    fn new(settings: MixerSettings, rate: u32, bpm: u16) -> Self {
        let dsp = ChannelMixer::new()
            .with_boost()
            .with_dry_headroom(settings.headroom);
        let mut mixer = Self {
            dsp,
            levels: settings.levels,
            enabled: [true; 4],
            patterns: settings.patterns,
            open: settings.echo_open,
            transport: Transport::Stopped,
            step: 0,
            elapsed: 0,
            ticks_per_frame: u64::from(bpm) * 4,
            ticks_per_step: u64::from(rate) * 60,
            gate: None,
        };
        for (group, levels) in [settings.levels, settings.reverb, settings.delay]
            .iter()
            .enumerate()
        {
            for track in 0u8..4 {
                mixer.gain(group, track, levels[usize::from(track)]);
            }
        }
        mixer
    }

    fn gain(&mut self, group: usize, track: u8, level: u8) {
        let message = match group {
            0 => {
                self.levels[usize::from(track)] = level;
                MixerMessage::Level {
                    track,
                    level: if self.enabled[usize::from(track)] {
                        level
                    } else {
                        0
                    },
                }
            }
            1 => MixerMessage::Send { track, level },
            _ => MixerMessage::SendTo {
                send: 1,
                track,
                level,
            },
        };
        set::<_, _, 4, 3>(&mut self.dsp, message);
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Only advance through the current slice and at most one positive step interval"
    )]
    fn render(&mut self, inputs: &[&[I24]], outputs: &mut [&mut [I24]], mut range: Range<usize>) {
        while !range.is_empty() {
            let mut gate = 0;
            for (track, pattern) in self.patterns.iter().enumerate() {
                if self.open && (self.transport == Transport::Stopped || pattern.active(self.step))
                {
                    gate |= 1 << track;
                }
            }
            if self.gate != Some(gate) {
                set::<_, _, 4, 3>(
                    &mut self.dsp,
                    MixerMessage::SendGate {
                        send: 1,
                        tracks: gate,
                    },
                );
                self.gate = Some(gate);
            }
            let frames = if self.transport == Transport::Playing {
                let remaining = (self.ticks_per_step - self.elapsed).div_ceil(self.ticks_per_frame);
                range
                    .len()
                    .min(usize::try_from(remaining).unwrap_or(usize::MAX))
            } else {
                range.len()
            };
            let end = range.start + frames;
            process::<_, _, 4, 3>(&mut self.dsp, inputs, outputs, range.start..end);
            range.start = end;
            if self.transport == Transport::Playing {
                self.elapsed += frames as u64 * self.ticks_per_frame;
                if self.elapsed >= self.ticks_per_step {
                    self.step = (self.step + 1) % 16;
                    self.elapsed -= self.ticks_per_step;
                }
            }
        }
    }
}

struct Master {
    dsp: MasterBus,
    eq: [i8; 3],
    eq_enabled: bool,
    dynamics: Dynamics,
    enabled: bool,
    headroom: u8,
    pan: [i8; 2],
    volume: f32,
    target_volume: f32,
    reduction: Option<Rc<Cell<f32>>>,
}

impl Master {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Two Q23 returns multiplied by pan gains up to 64 fit in i32"
    )]
    fn render(&mut self, inputs: &[&[I24]], outputs: &mut [&mut [I24]], range: Range<usize>) {
        for i in range.clone() {
            let center = inputs[0][i].inner() << self.headroom;
            let mut left = 0;
            let mut right = 0;
            for (&pan, input) in self.pan.iter().zip(&inputs[1..]) {
                let sample = input[i].inner();
                left += sample * (64 - i32::from(pan.max(0))) / 64;
                right += sample * (64 + i32::from(pan.min(0))) / 64;
            }
            let stereo = self.dsp.process_stereo(center, left, right);
            outputs[0][i] = stereo[0];
            outputs[1][i] = stereo[1];
        }
        // Leave the unity span on the original signal path. Slew both speakers
        // together on a fader move, reaching the target in at most 128 samples.
        if self.volume != 1. || self.target_volume != 1. {
            let [left, right] = outputs.first_chunk_mut::<2>().expect("bound stereo master");
            for (l, r) in left[range.clone()].iter_mut().zip(&mut right[range]) {
                self.volume += (self.target_volume - self.volume).clamp(-1. / 128., 1. / 128.);
                #[allow(clippy::cast_precision_loss, reason = "Q23 is exact in f32")]
                for s in [l, r] {
                    *s = I24::from_pcm_f32(s.inner() as f32 * self.volume);
                }
            }
        }
        if let Some(reduction) = &self.reduction {
            reduction.set(1. - self.dsp.dynamics_gain());
        }
    }
}

fn delay_spacing(time: DelayTime, bpm: u16) -> FxMessage {
    match time {
        DelayTime::Beats(beats) => FxMessage::BeatTime(BeatClock { bpm, beats }),
        DelayTime::Milliseconds(ms) => FxMessage::TimeMs(ms.clamp(1, 2000)),
    }
}

pub(crate) struct Effect<'a>(Processor<'a>);

enum Processor<'a> {
    Strip(Box<Strip>),
    Mixer(Mixer),
    Reverb(Reverb<'a>),
    Delay(Delay<'a>, DelayTime, u16),
    Master(Master),
}

impl<'a> Effect<'a> {
    #[cfg(test)]
    pub(crate) fn new(
        node: &Node,
        rate: u32,
        bpm: u16,
        storage: &'a mut EffectStorage,
    ) -> Result<Self, String> {
        Self::from_settings(EffectSettings::from_node(node)?, rate, bpm, storage)
    }

    pub(crate) fn from_settings(
        settings: EffectSettings,
        rate: u32,
        bpm: u16,
        storage: &'a mut EffectStorage,
    ) -> Result<Self, String> {
        if rate == 0 || bpm == 0 {
            return Err("sample rate and tempo must be nonzero".into());
        }
        let effect = match (settings, storage) {
            (EffectSettings::Strip(c), EffectStorage::Strip(reduction)) => {
                let mut strip = Strip::new(c, rate, bpm)?;
                strip.observe(reduction.clone());
                Processor::Strip(Box::new(strip))
            }
            (EffectSettings::Strip(c), EffectStorage::None) => {
                Processor::Strip(Box::new(Strip::new(c, rate, bpm)?))
            }
            (EffectSettings::Mixer(c), _) => Processor::Mixer(Mixer::new(c, rate, bpm)),
            (EffectSettings::Reverb(c), EffectStorage::Reverb(line)) => {
                let mut fx = Reverb::new(line);
                for message in [
                    FxMessage::Wet(c.wet),
                    FxMessage::Decay(c.decay),
                    FxMessage::Enabled(c.enabled),
                ] {
                    set::<_, _, 1, 1>(&mut fx, message)
                }
                Processor::Reverb(fx)
            }
            (EffectSettings::Delay(c), EffectStorage::Delay(line)) => {
                // Four beats at the slowest supported tempo also cover the free-time range.
                let capacity = BeatDivision::ONE
                    .turn(i8::MAX)
                    .frames(30, (rate, 1))
                    .ok_or("invalid delay clock")?;
                line.resize(
                    usize::try_from(capacity).map_err(|_| "delay line too large")?,
                    0,
                );
                let mut fx = Delay::new(line, rate).ok_or("empty delay line")?;
                for message in [
                    delay_spacing(c.time, bpm),
                    FxMessage::Wet(c.wet),
                    FxMessage::Feedback(c.feedback),
                    FxMessage::Enabled(c.enabled),
                ] {
                    set::<_, _, 1, 1>(&mut fx, message)
                }
                Processor::Delay(fx, c.time, bpm)
            }
            (EffectSettings::Master(c), EffectStorage::Master(reduction)) => {
                let mut dsp = MasterBus::new(rate).ok_or("zero sample rate")?;
                let volume = f32::from(c.volume) / 128.;
                dsp.edit(MasterControls::Eq(c.eq.enabled.then_some(c.eq.db)));
                dsp.edit(MasterControls::Dynamics(
                    c.dynamics_enabled.then_some(c.dynamics),
                ));
                Processor::Master(Master {
                    dsp,
                    eq: c.eq.db,
                    eq_enabled: c.eq.enabled,
                    volume,
                    target_volume: volume,
                    reduction: reduction.clone(),
                    dynamics: c.dynamics,
                    enabled: c.dynamics_enabled,
                    headroom: c.headroom,
                    pan: c.pan,
                })
            }
            _ => return Err("invalid storage for effect".into()),
        };
        Ok(Self(effect))
    }

    fn event(&mut self, message: Message) {
        match (&mut self.0, message) {
            (Processor::Strip(strip), Message::BassPreset(preset, _)) => {
                let rack = preset.rack();
                let [first, second] = crate::rack::Insert::bass_preset(preset);
                strip.edit(Edit::Insert(crate::rack::Slot::First, first));
                strip.edit(Edit::Insert(crate::rack::Slot::Second, second));
                strip.edit(Edit::Slicer(rack.slicer));
                strip.edit(Edit::SlicePattern(rack.slicer_steps));
            }
            (Processor::Mixer(mix), Message::BassPreset(preset, input)) => {
                let rack = preset.rack();
                mix.patterns[usize::from(input)] = rack.echo_steps;
                mix.gain(2, input, rack.echo_send);
                if rack.spatial {
                    mix.gain(1, input, 0);
                }
            }
            (Processor::Strip(strip), Message::Effect(edit)) => strip.edit(edit),
            (Processor::Mixer(mix), Message::Effect(Edit::EchoPattern(t, pattern))) => {
                mix.patterns[usize::from(t)] = pattern;
            }
            (Processor::Mixer(mix), Message::Effect(Edit::EchoInput(open))) => mix.open = open,
            (Processor::Mixer(mix), Message::Effect(Edit::Level(t, level))) => {
                mix.gain(0, t, level)
            }
            (Processor::Mixer(mix), Message::Effect(Edit::ChannelOn(t, on))) => {
                mix.enabled[usize::from(t)] = on;
                mix.gain(0, t, mix.levels[usize::from(t)]);
            }
            (
                Processor::Mixer(mix),
                Message::Effect(Edit::Send {
                    track,
                    delay,
                    level,
                }),
            ) => {
                mix.gain(if delay { 2 } else { 1 }, track, level.min(128));
            }
            (Processor::Reverb(fx), Message::Effect(edit)) => {
                let control = match edit {
                    Edit::Decay(v) => FxMessage::Decay(v),
                    Edit::Return(v) => FxMessage::Wet(v),
                    Edit::ReturnOn(on) => FxMessage::Enabled(on),
                    _ => return,
                };
                set::<_, _, 1, 1>(fx, control);
            }
            (Processor::Delay(fx, time, bpm), Message::Effect(edit)) => {
                let control = match edit {
                    Edit::Feedback(v) => FxMessage::Feedback(v),
                    Edit::Return(v) => FxMessage::Wet(v),
                    Edit::ReturnOn(on) => FxMessage::Enabled(on),
                    Edit::Time(t) => {
                        *time = t;
                        delay_spacing(t, *bpm)
                    }
                    _ => return,
                };
                set::<_, _, 1, 1>(fx, control);
            }
            (Processor::Master(master), Message::Effect(edit)) => match edit {
                Edit::Eq(gain, on) => {
                    master.eq = gain;
                    master.eq_enabled = on;
                    master.dsp.edit(MasterControls::Eq(on.then_some(gain)));
                }
                Edit::Dynamics(controls, on) => {
                    master.dynamics = controls;
                    master.enabled = on;
                    master
                        .dsp
                        .edit(MasterControls::Dynamics(on.then_some(controls)));
                }
                Edit::Output(v) => master.target_volume = f32::from(v.min(128)) / 128.,
                _ => {}
            },
            (Processor::Strip(strip), Message::Tempo(bpm)) => strip.set_tempo(bpm),
            (Processor::Mixer(mix), Message::Tempo(bpm)) => {
                mix.ticks_per_frame = 4 * u64::from(bpm)
            }
            (Processor::Delay(fx, time, tempo), Message::Tempo(bpm)) => {
                *tempo = bpm;
                if matches!(time, DelayTime::Beats(_)) {
                    set::<_, _, 1, 1>(fx, delay_spacing(*time, bpm));
                }
            }
            (Processor::Strip(strip), Message::Start) => {
                strip.clip_shape(0);
                strip.restart();
            }
            (Processor::Strip(strip), Message::Stop) => {
                strip.set_paused(false);
                strip.clip_shape(0);
            }
            (Processor::Strip(strip), Message::Pause) => strip.set_paused(true),
            (Processor::Strip(strip), Message::Resume) => strip.set_paused(false),
            (Processor::Strip(strip), Message::EndClip) => strip.clip_shape(0),
            (Processor::Strip(strip), Message::ClipControl(20, value)) => strip.clip_shape(value),
            (Processor::Mixer(mix), Message::Start) => {
                mix.transport = Transport::Playing;
                mix.step = 0;
                mix.elapsed = 0;
            }
            (Processor::Mixer(mix), Message::Resume) => mix.transport = Transport::Playing,
            (Processor::Mixer(mix), Message::Pause) => mix.transport = Transport::Paused,
            (Processor::Mixer(mix), Message::Stop) => mix.transport = Transport::Stopped,
            (Processor::Strip(strip), Message::Midi(MidiMessage::Control(cc, value))) => {
                strip.control(cc, value)
            }
            (Processor::Mixer(mix), Message::Midi(MidiMessage::Control(cc @ 16..=27, value))) => {
                let group = usize::from(cc.saturating_sub(16) / 4);
                let limit = if group == 0 { 255 } else { 128 };
                mix.gain(group, cc % 4, cc_scale(value, limit));
            }
            (Processor::Mixer(mix), Message::Midi(MidiMessage::Control(64, value))) => {
                mix.open = value >= 64
            }
            (Processor::Reverb(fx), Message::Midi(MidiMessage::Control(cc, value))) => {
                let message = match cc {
                    91 => FxMessage::Wet(value),
                    70 => FxMessage::Decay(value),
                    64 => FxMessage::Enabled(value >= 64),
                    _ => return,
                };
                set::<_, _, 1, 1>(fx, message);
            }
            (Processor::Delay(fx, ..), Message::Midi(MidiMessage::Control(cc, value))) => {
                let message = match cc {
                    91 => FxMessage::Wet(value),
                    70 => FxMessage::Feedback(cc_scale(value, 95)),
                    64 => FxMessage::Enabled(value >= 64),
                    _ => return,
                };
                set::<_, _, 1, 1>(fx, message);
            }
            (Processor::Master(master), Message::Midi(MidiMessage::Control(cc, value))) => match cc
            {
                20..=22 => {
                    master.eq[usize::from(cc.saturating_sub(20))] = eq_db(value);
                    master
                        .dsp
                        .edit(MasterControls::Eq(master.eq_enabled.then_some(master.eq)));
                }
                23 | 64 => {
                    if cc == 23 {
                        master.dynamics.makeup_db = cc_scale(value, 12);
                    } else {
                        master.enabled = value >= 64;
                    }
                    master.dsp.edit(MasterControls::Dynamics(
                        master.enabled.then_some(master.dynamics),
                    ));
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn span(&mut self, inputs: &[&[I24]], outputs: &mut [&mut [I24]], range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        match &mut self.0 {
            Processor::Strip(strip) => {
                let output = &mut outputs[0][range.clone()];
                output.copy_from_slice(&inputs[0][range.clone()]);
                strip.render(output, &inputs[1..], range);
            }
            Processor::Mixer(mix) => mix.render(inputs, outputs, range),
            Processor::Reverb(fx) => process::<_, _, 1, 1>(fx, inputs, outputs, range),
            Processor::Delay(fx, ..) => process::<_, _, 1, 1>(fx, inputs, outputs, range),
            Processor::Master(master) => master.render(inputs, outputs, range),
        }
    }
}

impl Process<Message, I24> for Effect<'_> {
    fn inlets(&self) -> &[Port] {
        use Port::{Message as M, Signal as S};
        match self.0 {
            Processor::Strip(ref strip) if strip.multi_key => &[M, S, S, S, S, S],
            Processor::Strip(_) => &[M, S, S],
            Processor::Mixer(_) => &[M, S, S, S, S],
            Processor::Delay(..) | Processor::Reverb(_) => &[M, S],
            Processor::Master(_) => &[M, S, S, S],
        }
    }

    fn outlets(&self) -> &[Port] {
        match self.0 {
            Processor::Strip(_) | Processor::Reverb(_) | Processor::Delay(..) => &[Port::Signal],
            Processor::Master(_) => &[Port::Signal; 2],
            Processor::Mixer(_) => &[Port::Signal; 3],
        }
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        let mut first = 0;
        for event in cx.events {
            self.span(cx.inputs, cx.outputs, first..event.frame);
            self.event(event.message);
            first = event.frame;
        }
        self.span(cx.inputs, cx.outputs, first..cx.frames);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    mod live;

    fn node(kind: &str, options: &[(&str, &str)]) -> Node {
        Node {
            alias: kind.into(),
            kind: kind.into(),
            line: 1,
            options: options.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
        }
    }

    fn event(frame: usize, message: Message) -> Event<Message> {
        Event {
            frame,
            port: 0,
            message,
        }
    }

    #[test]
    fn slowing_the_transport_retains_full_beat_echoes_and_fixed_millisecond_delays() {
        for (spacing, expected) in [(("beats", "4"), 8_000), (("time-ms", "300"), 300)] {
            let node = node("delay", &[spacing, ("wet", "128"), ("feedback", "0")]);
            let mut storage = EffectStorage::new("delay", false);
            let mut effect = Effect::new(&node, 1_000, 240, &mut storage).expect("valid echo");
            let mut input = vec![I24::default(); 8_001];
            input[0] = I24::new_unchecked(1 << 20);
            let mut output = vec![I24::default(); input.len()];
            effect.process(&mut ProcessContext {
                frames: input.len(),
                inputs: &[&input],
                outputs: &mut [&mut output],
                events: &[event(0, Message::Tempo(30))],
                emit: &mut Err,
            });
            assert_eq!(output.iter().position(|x| x.inner() != 0), Some(expected));
        }
    }

    #[test]
    fn beat_echo_gates_one_send_and_keeps_the_dry_mix() {
        // The first 160 samples use 300 BPM. At 240 BPM the remainder of
        // this sixteenth takes 300 more samples without restarting its gate.
        let node = node(
            "mixer4",
            &[("delay", "128,0,0,0"), ("echo1", "x...............")],
        );
        let mut storage = EffectStorage::None;
        let mut mixer = Effect::new(&node, 8000, 300, &mut storage).expect("valid mixer");
        let sample = I24::new_unchecked(1 << 19);
        let zero = I24::default();
        let input = [sample; 500];
        let silence = [zero; 500];
        let [mut dry, mut verb, mut echo] = [[zero; 500]; 3];
        mixer.process(&mut ProcessContext {
            frames: 500,
            inputs: &[&input, &silence, &silence, &silence],
            outputs: &mut [&mut dry, &mut verb, &mut echo],
            events: &[
                event(0, Message::Start),
                event(160, Message::Tempo(240)),
                event(470, Message::Stop),
            ],
            emit: &mut Err,
        });
        assert_eq!(dry, input);
        assert_eq!(verb, silence);
        assert_eq!(echo[..460], input[..460]);
        assert_eq!(echo[460..470], silence[460..470]);
        assert_eq!(echo[470..], input[470..]);
    }

    #[test]
    fn midi_toggles_the_slicer_at_its_event_frame() {
        let node = node("strip", &[("slice-pattern", "................")]);
        let mut storage = EffectStorage::None;
        let mut strip = Effect::new(&node, 8000, 120, &mut storage).expect("valid strip");
        let input = [I24::new_unchecked(1 << 19); 128];
        let mut out = [I24::default(); 128];
        let toggle = |value| Message::Midi(MidiMessage::Control(84, value));
        strip.process(&mut ProcessContext {
            frames: 128,
            inputs: &[&input, &input],
            outputs: &mut [&mut out],
            events: &[event(20, toggle(127)), event(80, toggle(0))],
            emit: &mut Err,
        });
        assert_eq!(out[..20], input[..20]);
        assert!(out[32..80].iter().all(|s| s.inner() == 0));
        assert_eq!(out[95..], input[95..]);
    }
}
