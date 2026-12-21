//! Measurements of native patch entities, independent of rack layout.
//!
//! An editor observes the physical output and mixer input ports by default.
//! Additional native signal ports can be selected at graph binding. Readings
//! are published only when the output accepts the corresponding audio block.
//! A node ID belongs to the graph bound to that editor, not to another session.

pub use wavegraph_audio::meter::{GainReduction, PeakLevel};
use wavegraph_audio::{Block, FRAMES};
use wavegraph_core::sample::I24;
use wavegraph_core::{Op, component::ComponentStore};
use wavegraph_remote::Graph;

use std::io;

/// A signal measurement entity. Port indices count signal ports only, in
/// the order of the native process's declared ports (not message ports).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum SignalTap {
    /// The physical stereo output; a scope downmixes it to mono.
    Main,
    /// A native process's input, before that process applies gain or effects.
    Inlet {
        /// Node ID in the bound graph.
        node: u8,
        /// Zero-based signal inlet ordinal.
        port: u8,
    },
    /// A native process's output, after that process.
    Outlet {
        /// Node ID in the bound graph.
        node: u8,
        /// Zero-based signal outlet ordinal.
        port: u8,
    },
}

/// A dynamics measurement entity. Insert addresses refer to the slot, not
/// to a particular implementation: replacing a compressor removes its reading.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum DynamicsTap {
    /// Combined compressor and limiter attenuation, excluding makeup.
    Master(u8),
    /// The sidechain insert's low-band attenuation relative to its unkeyed gain.
    Insert {
        /// Strip node ID in the bound graph.
        node: u8,
        /// Zero-based serial insert slot.
        slot: u8,
    },
}

/// Measurements from one submitted audio block. Missing components are distinct
/// from silence or zero gain reduction. The host owns the storage and lifetime.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Measurements {
    pub(crate) peaks: Vec<(SignalTap, PeakLevel)>,
    pub(crate) reductions: Vec<(DynamicsTap, GainReduction)>,
}

impl Measurements {
    /// Read the peak of an observed signal.
    #[must_use]
    pub fn peak(&self, tap: SignalTap) -> Option<PeakLevel> {
        self.get(tap).copied()
    }

    /// Read the attenuation of an observed dynamics processor.
    #[must_use]
    pub fn reduction(&self, tap: DynamicsTap) -> Option<GainReduction> {
        self.get(tap).copied()
    }

    /// Iterate the observed signal peaks.
    pub fn peaks(&self) -> impl Iterator<Item = (SignalTap, PeakLevel)> + '_ {
        self.peaks.iter().copied()
    }

    /// Iterate the dynamics processors that produced a reading.
    pub fn reductions(&self) -> impl Iterator<Item = (DynamicsTap, GainReduction)> + '_ {
        self.reductions.iter().copied()
    }

    pub(crate) fn copy_from(&mut self, source: &Self) {
        self.peaks.clone_from(&source.peaks);
        self.reductions.clone_from(&source.reductions);
    }
}

impl ComponentStore<SignalTap, PeakLevel> for Measurements {
    fn get(&self, entity: SignalTap) -> Option<&PeakLevel> {
        self.peaks
            .iter()
            .find(|(tap, _)| *tap == entity)
            .map(|(_, p)| p)
    }
}

impl ComponentStore<DynamicsTap, GainReduction> for Measurements {
    fn get(&self, entity: DynamicsTap) -> Option<&GainReduction> {
        self.reductions
            .iter()
            .find(|(tap, _)| *tap == entity)
            .map(|(_, r)| r)
    }
}

/// Resolve requested signal addresses to the immutable schedule's bus indices
/// once, outside the render loop. Bus buffers are not reused within a block.
#[derive(Debug)]
pub(crate) struct Plan {
    buses: Vec<(SignalTap, usize)>,
    pub(crate) first_mixer: Option<u8>,
    pub(crate) first_master: Option<u8>,
}

impl Plan {
    pub(crate) fn new(graph: &Graph, additional: &[SignalTap]) -> io::Result<Self> {
        let mut buses = Vec::new();
        let mut base = 0usize;
        let (_, mut code) = graph
            .program
            .split_first()
            .ok_or(io::ErrorKind::InvalidData)?;
        while !code.is_empty() {
            let (op, rest) = Op::decode(code).map_err(|_| io::ErrorKind::InvalidData)?;
            match op {
                Op::Call {
                    object,
                    inputs,
                    outputs,
                } => {
                    let mixer = graph.nodes[usize::from(object)].kind == "mixer4";
                    for (port, &bus) in inputs.iter().enumerate() {
                        let tap = SignalTap::Inlet {
                            node: object,
                            port: u8::try_from(port).map_err(|_| io::ErrorKind::InvalidData)?,
                        };
                        if mixer || additional.contains(&tap) {
                            buses.push((tap, usize::from(bus)));
                        }
                    }
                    for port in 0..outputs {
                        let tap = SignalTap::Outlet { node: object, port };
                        if additional.contains(&tap) {
                            buses.push((tap, base.saturating_add(usize::from(port))));
                        }
                    }
                    base = base.saturating_add(usize::from(outputs));
                }
                Op::Gain { .. } | Op::Mix { .. } => base = base.saturating_add(1),
            }
            code = rest;
        }
        if additional
            .iter()
            .any(|tap| *tap != SignalTap::Main && !buses.iter().any(|(bound, _)| bound == tap))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unknown signal tap",
            ));
        }
        let first = |kind| graph.nodes.iter().find(|n| n.kind == kind).map(|n| n.id);
        Ok(Self {
            buses,
            first_mixer: first("mixer4"),
            first_master: first("master"),
        })
    }

    pub(crate) fn taps(&self) -> Vec<SignalTap> {
        self.buses.iter().map(|(tap, _)| *tap).collect()
    }

    pub(crate) fn buffer(&self, reductions: usize, instruments: usize) -> Frame {
        Frame {
            #[cfg(feature = "phrases")]
            loops: Vec::new(),
            measurements: Measurements {
                peaks: Vec::with_capacity(self.buses.len().saturating_add(1)),
                reductions: Vec::with_capacity(reductions),
            },
            taps: Vec::with_capacity(self.buses.len()),
            controls: Vec::with_capacity(instruments),
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Shifting signed 24-bit PCM by eight gives signed 16-bit PCM."
    )]
    pub(crate) fn capture(&self, buses: &[[I24; FRAMES]], output: &Block, frame: &mut Frame) {
        let mut peaks = [0u32; 2];
        for stereo in output {
            for (peak, sample) in peaks.iter_mut().zip(stereo) {
                *peak = (*peak).max(sample.unsigned_abs());
            }
        }
        frame.measurements.peaks.clear();
        frame.measurements.peaks.push((
            SignalTap::Main,
            PeakLevel::Stereo(peaks.map(PeakLevel::q23)),
        ));
        frame.taps.clear();
        for &(tap, bus) in &self.buses {
            let mut peak = 0;
            let samples = buses[bus].map(|sample| {
                let q23 = sample.inner();
                peak = peak.max(q23.unsigned_abs());
                (q23 >> 8) as i16
            });
            frame
                .measurements
                .peaks
                .push((tap, PeakLevel::Mono(PeakLevel::q23(peak))));
            frame.taps.push(TapBlock { tap, samples });
        }
    }
}

#[derive(Debug)]
pub(crate) struct TapBlock {
    pub(crate) tap: SignalTap,
    pub(crate) samples: [i16; FRAMES],
}

/// Recycled with a queued PCM block. No allocation or UI synchronization is
/// needed to fill it; capacity is determined by the bound graph.
#[derive(Debug, Default)]
pub(crate) struct Frame {
    #[cfg(feature = "phrases")]
    pub(crate) loops: Vec<crate::live::LoopStatus>,
    pub(crate) measurements: Measurements,
    pub(crate) taps: Vec<TapBlock>,
    pub(crate) controls: Vec<(u8, wavegraph_instrument::Snapshot)>,
}

/// Render-thread-only handles to the native dynamics processors' readings.
#[derive(Debug)]
pub(crate) enum ReductionProbe {
    Master(u8, alloc::rc::Rc<core::cell::Cell<f32>>),
    Strip(u8, InsertMeter),
}

pub(crate) type InsertMeter = alloc::rc::Rc<core::cell::Cell<[Option<f32>; 2]>>;

impl ReductionProbe {
    pub(crate) fn capture(&self, readings: &mut Vec<(DynamicsTap, GainReduction)>) {
        match self {
            Self::Master(node, meter) => {
                readings.push((DynamicsTap::Master(*node), GainReduction(meter.get())));
            }
            Self::Strip(node, meter) => {
                for (slot, value) in [0, 1].into_iter().zip(meter.get()) {
                    if let Some(value) = value {
                        readings.push((
                            DynamicsTap::Insert { node: *node, slot },
                            GainReduction(value),
                        ));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MidiCommand, compile, editor::Command, engine};

    #[test]
    fn independent_mixers_and_native_outlets_have_distinct_components() -> io::Result<()> {
        let source = "node kick tr808 steps=36!\n\
            gain silent kick.out 0\n\
            node first mixer4 levels=0,0,0,0\n\
            connect kick.out first.a\n\
            connect silent.out first.b\n\
            connect silent.out first.c\n\
            connect silent.out first.d\n\
            node second mixer4 levels=0,0,0,0\n\
            connect silent.out second.a\n\
            connect kick.out second.b\n\
            connect silent.out second.c\n\
            connect silent.out second.d\n\
            output left first.dry\n\
            output right second.dry";
        let patch = engine::PreparedPatch::new(compile(source)?)?;
        engine::with_renderer_observed(patch, 122, true, |renderer, graph| {
            let kick = graph.node("kick").expect("kick node").id;
            let first = graph.node("first").expect("first mixer").id;
            let second = graph.node("second").expect("second mixer").id;
            let outlet = SignalTap::Outlet {
                node: kick,
                port: 0,
            };
            let unobserved = SignalTap::Outlet {
                node: first,
                port: 0,
            };
            let invalid = SignalTap::Outlet {
                node: kick,
                port: u8::MAX,
            };
            assert!(Plan::new(&graph, &[invalid]).is_err());
            let plan = Plan::new(&graph, &[outlet, outlet])?;
            let mut frame = renderer.observation_buffer(&plan);
            let capacity = frame.taps.capacity();
            let mut output = [[0; 2]; FRAMES];
            renderer.render_commands(
                core::iter::once(Command::Midi(MidiCommand::Play)),
                &mut output,
            )?;
            renderer.measure(&plan, &output, &mut frame);
            let m = &frame.measurements;
            let peak = m.peak(outlet).expect("observed kick outlet");
            assert!(peak.maximum() > 0.0);
            assert_eq!(
                m.peak(SignalTap::Inlet {
                    node: first,
                    port: 0
                }),
                Some(peak)
            );
            assert_eq!(
                m.peak(SignalTap::Inlet {
                    node: second,
                    port: 1
                }),
                Some(peak)
            );
            assert_eq!(
                m.peak(SignalTap::Inlet {
                    node: first,
                    port: 1
                }),
                Some(PeakLevel::Mono(0.0))
            );
            assert_eq!(
                m.peak(SignalTap::Inlet {
                    node: second,
                    port: 0
                }),
                Some(PeakLevel::Mono(0.0))
            );
            assert_eq!(m.peak(SignalTap::Main), Some(PeakLevel::Stereo([0.; 2])));
            assert_eq!(m.peak(unobserved), None);
            assert_eq!(frame.taps.len(), 9);
            assert_eq!(frame.taps.capacity(), capacity);
            Ok(())
        })
    }
}
