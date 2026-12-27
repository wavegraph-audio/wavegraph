//! Compare deferred Q23 evaluation with an eager graph that stores every
//! wide plane. Native meters and the host see only the PCM projection.

use core::{array, cell::Cell};
use wavegraph_core::sample::I24;
use wavegraph_dsp::{
    Port, Process, ProcessContext,
    bytecode::{Error, Program, VERSION},
    dsp::Software,
};

const FRAMES: usize = 513;

/// Object zero supplies the stereo pairs. Each subsequent object observes
/// one pair and advances the cursor, catching skipped or replayed calls.
struct Probe<'a> {
    id: usize,
    cursor: &'a Cell<usize>,
    inputs: Option<[u8; 2]>,
    pcm: &'a [[I24; FRAMES]],
}

impl Process<(), I24> for Probe<'_> {
    fn inlets(&self) -> &[Port] {
        if self.inputs.is_some() {
            &[Port::Signal; 2]
        } else {
            &[]
        }
    }

    fn outlets(&self) -> &[Port] {
        if self.inputs.is_some() {
            &[]
        } else {
            &[Port::Signal; 6]
        }
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, (), I24>) {
        assert_eq!(self.cursor.get(), self.id);
        self.cursor.set(self.id.saturating_add(1));
        if let Some(pair) = self.inputs {
            for (channel, bus) in pair.into_iter().enumerate() {
                assert_eq!(cx.inputs[channel], &self.pcm[usize::from(bus)][..cx.frames]);
            }
        } else {
            for (bus, output) in cx.outputs.iter_mut().enumerate() {
                output.copy_from_slice(&self.pcm[bus][..cx.frames]);
            }
        }
    }
}

#[test]
fn stereo_meters_match_eager_counts_across_cache_boundaries() -> Result<(), Error> {
    // A fixed seed varies signed samples across channels and frames.
    // Keep the high 24 bits of the signed word to span the PCM range.
    let mut seed = 0x5040_0023_u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed
    };
    let mut wide: Vec<[i64; FRAMES]> = (0..6)
        .map(|_| array::from_fn(|_| i64::from(next().cast_signed() >> 8)))
        .collect();
    let mut code = vec![VERSION, 1, 0, 0, 6];
    let mut probes = vec![None];
    let mut pairs = [[0, 1], [2, 3], [4, 5]];

    // Six metered values stay live between successive rounds. Repeated
    // doubling uses the same operand twice and reaches both i32 rails.
    // Two trims bring those results back inside PCM, exposing lost bits.
    // Then mix in older buses and vary the gain to exercise plane reuse.
    for step in 0..24 {
        for pair in &mut pairs {
            for bus in &mut *pair {
                let dst = u8::try_from(wide.len()).map_err(|_| Error::Capacity)?;
                let byte = next().to_be_bytes()[0];
                let [op, arg] = match step {
                    0..=9 => [3, *bus],
                    10 => [2, 1],
                    11 => [2, 32],
                    _ if next() & 0x8000_0000 == 0 => [2, byte],
                    _ => [3, byte % dst],
                };
                code.extend([op, *bus, arg]);

                // The largest product fits in 40 bits. Floor division
                // models the seven fractional gain bits for either sign.
                let plane = array::from_fn(|t| {
                    let x = wide[usize::from(*bus)][t];
                    let y = if op == 2 {
                        (x * i64::from(arg)).div_euclid(128)
                    } else {
                        x + wide[usize::from(arg)][t]
                    };
                    y.clamp(i64::from(i32::MIN), i64::from(i32::MAX))
                });
                wide.push(plane);
                *bus = dst;
            }
            let id = u8::try_from(probes.len()).map_err(|_| Error::Capacity)?;
            code.extend([1, id, 2, 0, pair[0], pair[1]]);
            probes.push(Some(*pair));
        }
        // Alternate the order so an outer pair can follow its own
        // meter immediately or compete with the other two.
        pairs.reverse();
    }

    // Project only after computing every wide result. A meter must have
    // no effect on any arithmetic consumer of the same bus.
    let pcm: Vec<_> = wide
        .into_iter()
        .map(|plane| {
            plane.map(|count| I24::from_pcm_i32(i32::try_from(count).expect("clamped to i32")))
        })
        .collect();
    let program = Program::<256>::load(&code, &pairs[0])?;
    let cursor = Cell::new(0);
    let mut nodes: Vec<_> = probes
        .into_iter()
        .enumerate()
        .map(|(id, inputs)| Probe {
            id,
            inputs,
            cursor: &cursor,
            pcm: &pcm,
        })
        .collect();
    let calls = nodes.len();
    let mut objects: Vec<_> = nodes.iter_mut().collect();
    let mut patch = program.bind_nodes(&mut objects)?;
    let mut buses = vec![[I24::SILENCE; FRAMES]; program.buses()];
    assert_eq!(buses.len(), pcm.len());

    // A 512-word store fits four, three, two, one, or zero planes.
    // Exercise both sides of each transition on the same binding.
    for frames in [0, 1, 128, 129, 170, 171, 256, 257, 512, 513] {
        cursor.set(0);
        buses.fill([I24::SILENCE; FRAMES]);
        if frames == FRAMES {
            patch.render(&mut Software, &mut buses, &[], |_, e| Err(e))?;
        } else {
            let mut views: Vec<_> = buses.iter_mut().map(|b| &mut b[..frames]).collect();
            patch.render_slices(&mut Software, &mut views, frames, &[], |_, e| Err(e))?;
        }
        assert_eq!(cursor.get(), calls);
        for (id, bus) in buses.iter().enumerate() {
            assert_eq!(
                &bus[..frames],
                &pcm[id][..frames],
                "{frames} frames, bus {id}"
            );
        }
    }
    Ok(())
}
