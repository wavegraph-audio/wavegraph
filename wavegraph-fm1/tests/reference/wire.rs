//! Check v1 acceptance independently of both the encoder and the VM.
//! A changed byte can describe a different valid graph. The expected
//! result is agreement with the grammar, not blanket rejection.

use super::{CODE, I24, Port, Probe, Software, TAPS, budget};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
};
use wavegraph_core::{Dsp, bytecode::Resources};
use wavegraph_dsp::bytecode::{Program, verify};

/// Read the v1 grammar with slice patterns instead of `Op::decode`.
/// Keep explicit lists of the objects called and the values produced.
/// That makes this check independent of the VM's bit set and bus counter.
fn requirements(bytes: &[u8], taps: &[u8]) -> Option<Resources> {
    let mut rest = bytes.strip_prefix(&[1])?;
    let mut objects = Vec::new();
    let mut values = Vec::new();
    let mut report = Resources::default();

    while !rest.is_empty() {
        // Read all operands against the old set. Gain and mix each add
        // one result. Only calls consume object state and native ports.
        let (outputs, next) = match rest {
            [1, id, inputs, outputs, tail @ ..] if !objects.contains(id) => {
                let (args, next) = tail.split_at_checked(usize::from(*inputs))?;
                if !args.iter().all(|arg| values.contains(arg)) {
                    return None;
                }
                objects.push(*id);
                report.max_inputs = report.max_inputs.max(args.len());
                report.max_outputs = report.max_outputs.max(usize::from(*outputs));
                (*outputs, next)
            }
            [2, source, _, next @ ..] if values.contains(source) => (1, next),
            [3, a, b, next @ ..] if values.contains(a) && values.contains(b) => (1, next),
            _ => return None,
        };

        // The next index must fit in a byte. The final count can be 256.
        for _ in 0..outputs {
            values.push(u8::try_from(values.len()).ok()?);
        }
        report.operations = report.operations.saturating_add(1);
        rest = next;
    }

    // Exports can repeat, and a sparse native table must still reach its
    // largest index. Neither creates another result or another call.
    if !taps.iter().all(|tap| values.contains(tap)) {
        return None;
    }
    report.taps = taps.len();
    report.values = values.len();
    report.objects = objects
        .iter()
        .max()
        .map_or(0, |&id| usize::from(id).saturating_add(1));
    report.calls = objects.len();
    Some(report)
}

/// Give code and taps separate lengths so even a truncated instruction
/// has an unambiguous end. Only accepted programs carry a report.
fn write_image(out: &mut impl Write, bytes: &[u8], taps: &[u8]) -> io::Result<()> {
    write!(out, "{}", bytes.len())?;
    for byte in bytes {
        write!(out, " {byte}")?;
    }
    write!(out, " {}", taps.len())?;
    for tap in taps {
        write!(out, " {tap}")?;
    }
    Ok(())
}

/// Compare both VM entry points with the grammar. Lean checks the portable
/// verifier's result before the FM-1's smaller instruction and port limits.
fn check(bytes: &[u8], taps: &[u8], cases: &mut Option<BufWriter<File>>) -> io::Result<()> {
    let expected = requirements(bytes, taps);
    let verified = verify(bytes, taps).ok();
    assert_eq!(verified, expected, "{bytes:?} {taps:?}");

    // A valid stream can still exceed either inline table. Binding to
    // the actual processors and reserving their buffers are later checks.
    let fits = expected.filter(|r| {
        r.operations <= budget::OPS && r.max_inputs.max(r.max_outputs) <= budget::PORTS
    });
    let loaded = Program::<{ budget::OPS }, { budget::PORTS }>::load(bytes, taps);
    assert_eq!(
        loaded.ok().map(|p| p.resources()),
        fits,
        "{bytes:?} {taps:?}"
    );

    if let Some(out) = cases {
        write_image(out, bytes, taps)?;
        if let Some(r) = verified {
            write!(
                out,
                " {} {} {} {} {} {} {}",
                r.operations, r.objects, r.calls, r.values, r.taps, r.max_inputs, r.max_outputs
            )?;
        }
        writeln!(out)?;
    }
    Ok(())
}

/// Render two one-frame sources through a shared sum. The native relay
/// receives a PCM copy. A second reader halves the original wide sum and
/// a third amplifies it before trimming it back into the PCM range.
fn check_chain(x: I24, y: I24, cases: &mut Option<BufWriter<File>>) -> io::Result<()> {
    let code = [
        1, 1, 0, 0, 1, // x
        1, 1, 0, 1, // y
        3, 0, 1, // shared sum
        1, 2, 1, 1, 2, // PCM relay
        2, 3, 64, // half of the relay
        2, 2, 64, // half of the original sum
        2, 2, 255, // the product can exceed i32
        2, 6, 32, // quarter of the amplified signal
    ];
    let taps = [2, 4, 5, 7];
    let vm_error = |e| io::Error::other(format!("headroom case failed with {e:?}"));
    let program = Program::<8>::load(&code, &taps).map_err(vm_error)?;
    let mut nodes = [x, y, I24::SILENCE].map(|word| Probe {
        count: word.inner(),
        inputs: vec![],
        outputs: vec![Port::Signal],
    });
    nodes[2].inputs.push(Port::Signal);
    let mut objects = nodes.each_mut();
    let mut patch = program.bind_nodes(&mut objects).map_err(vm_error)?;
    let mut buses = [[I24::SILENCE; 1]; 8];
    patch
        .render(&mut Software, &mut buses, &[], |_, e| Err(e))
        .map_err(vm_error)?;

    // Independent integer formulas distinguish the two paths even when
    // the shared tap itself clips. Both positive divisors round down.
    let [sum, relay, half, trimmed] = taps.map(|id| buses[usize::from(id)][0].inner());
    let total = x.inner().saturating_add(y.inner());
    assert_eq!(sum, I24::from_pcm_i32(total).inner());
    assert_eq!(relay, sum.div_euclid(2));
    assert_eq!(half, total.div_euclid(2));
    let product = i64::from(total).saturating_mul(255);
    assert_eq!(i64::from(trimmed), product.div_euclid(128).div_euclid(4));
    if let Some(out) = cases {
        write!(out, "chain {} {} ", x.inner(), y.inner())?;
        write_image(out, &code, &taps)?;
        writeln!(out, " {sum} {relay} {half} {trimmed}")?;
    }
    Ok(())
}

/// Compare the software mixer with the clipped sum and record both orders
/// of a half gain and a mix. Counts are signed PCM words throughout.
fn check_mixes(cases: &mut Option<BufWriter<File>>) -> io::Result<()> {
    // Adding 0 and ±1 to each rail hits the boundary and both neighbors.
    // Two positive half-scale counts sum to 2^23. Replacing them with
    // the two adjacent odd counts keeps that sum but changes rounding
    // when gain comes first. At 3/4 scale even inputs isolate clipping.
    let lo = I24::MIN.inner();
    let hi = I24::MAX.inner();
    let inputs = [
        lo, -4_194_304, -3, -1, 0, 1, 3, 4_194_303, 4_194_304, 4_194_305, 6_291_456, hi,
    ]
    .map(I24::from_pcm_i32);
    for x in inputs {
        for y in inputs {
            check_chain(x, y, cases)?;

            // Equal operands can come from two cables reading the same bus.
            // Feed that bus to both ports and write to a distinct result.
            let left = [x];
            let right = [y];
            let mut mixed = [I24::SILENCE];
            Software.mix(&left, if x == y { &left } else { &right }, &mut mixed);

            // Halving the clipped sum loses headroom when the sum exceeds
            // a rail. Halving the inputs first can instead round twice.
            let mut after = [I24::SILENCE];
            let mut halves = [I24::SILENCE; 2];
            let mut before = [I24::SILENCE];
            Software.gain(&mixed, 64, &mut after);
            Software.gain(&[x, y], 64, &mut halves);
            Software.mix(&[halves[0]], &[halves[1]], &mut before);

            // In 32 bits each sum is exact. Euclidean division by two gives
            // the floor even for negative odd counts. Two halved samples
            // sum to at most 2^23 - 2 and at least -2^23, so they always fit.
            let (a, b) = (x.inner(), y.inner());
            let sum = a.saturating_add(b).clamp(lo, hi);
            assert_eq!(mixed[0].inner(), sum);
            assert_eq!(after[0].inner(), sum.div_euclid(2));
            assert_eq!(
                before[0].inner(),
                a.div_euclid(2).saturating_add(b.div_euclid(2))
            );

            if let Some(out) = cases {
                writeln!(
                    out,
                    "mix {a} {b} {} {} {}",
                    mixed[0].inner(),
                    after[0].inner(),
                    before[0].inner()
                )?;
            }
        }
    }
    Ok(())
}

#[test]
fn every_truncation_and_single_byte_edit_of_both_racks() -> io::Result<()> {
    // Ordinary host tests need no files. CI replays the same cases in Lean.
    let mut cases = std::env::var_os("WAVEGRAPH_LEAN_CASES")
        .map(File::create)
        .transpose()?
        .map(BufWriter::new);

    for (route, (code, taps)) in ["full", "half"].into_iter().zip(CODE.into_iter().zip(TAPS)) {
        // Check these two images against their source graphs in Lean.
        // A channel swap could preserve every count checked below.
        if let Some(out) = &mut cases {
            write!(out, "rack {route} ")?;
            write_image(out, code, &taps)?;
            writeln!(out)?;
        }

        for end in 0..=code.len() {
            check(&code[..end], &taps, &mut cases)?;
        }

        // Keep the code/tap boundary fixed while changing one position
        // at a time. Restore its old value before moving to the next.
        let mut image = [code, &taps].concat();
        for index in 0..image.len() {
            let old = image[index];
            for value in 0..=u8::MAX {
                if value != old {
                    image[index] = value;
                    let (program, outputs) = image.split_at(code.len());
                    check(program, outputs, &mut cases)?;
                }
            }
            image[index] = old;
        }
    }

    // Object 7 needs eight slots. Mixing its one bus with itself, then
    // selecting that sum twice, still advances only one processor.
    check(&[1, 1, 7, 0, 1, 3, 0, 0], &[1, 1], &mut cases)?;

    // A 255-output source and one gain fill the bus table. A sink can
    // still read bus 255, but calling the sink twice or appending a
    // 257th bus must fail. A zero-output call still owns a state slot.
    let full = [1, 1, 0, 0, 255, 2, 254, 64, 1, 255, 1, 0, 255];
    check(&full, &[255], &mut cases)?;
    for extra in [&[1, 255, 1, 0, 255][..], &[2, 255, 64]] {
        check(&[&full[..], extra].concat(), &[255], &mut cases)?;
    }

    check_mixes(&mut cases)?;

    if let Some(mut out) = cases {
        // Exercise the public compatibility constructor before any DSP.
        // A word one count above MAX used to change sign on conversion.
        for word in [
            i32::MIN,
            -8_388_609,
            -8_388_608,
            -1,
            0,
            1,
            8_388_607,
            8_388_608,
            i32::MAX,
        ] {
            writeln!(out, "pcm {word} {}", I24::new_unchecked(word).inner())?;
        }

        // A signed ramp rounds its displacement toward zero. Exercise
        // both directions, the largest step count, and clamped positions.
        for (a, b) in [(i16::MIN, i16::MAX), (i16::MAX, i16::MIN), (-1, 0), (0, -1)] {
            for n in [3, 10_000, u16::MAX] {
                let steps = core::num::NonZeroU16::new(n).expect("positive step count");
                for t in [i64::MIN, 0, 1, i64::from(n) / 2, i64::from(n), i64::MAX] {
                    let y = I24::interpolate_pcm16(a, b, t, steps).inner();
                    writeln!(out, "ramp {a} {b} {t} {n} {y}")?;
                }
            }
        }

        // Odd counts expose rounding at half gain. Both Q23 rails expose
        // clipping above unity. Replay the software backend's signed counts.
        let inputs = [I24::MIN.inner(), -3, -1, 0, 1, 3, I24::MAX.inner()].map(I24::from_pcm_i32);
        let mut outputs = inputs.map(|_| I24::SILENCE);
        for level in [0, 1, 64, 127, 128, 129, 255] {
            Software.gain(&inputs, level, &mut outputs);
            for (x, y) in inputs.into_iter().zip(outputs) {
                writeln!(out, "gain {} {level} {}", x.inner(), y.inner())?;
            }
        }
        out.flush()?;
    }
    Ok(())
}
