//! Check v1 acceptance independently of both the encoder and the VM.
//! A changed byte can describe a different valid graph. The expected
//! result is agreement with the grammar, not blanket rejection.

use super::{CODE, I24, Software, TAPS, budget};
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

    // Prefix each byte sequence with its length so even truncated code
    // has an unambiguous end. Only accepted programs carry a report.
    if let Some(out) = cases {
        write!(out, "{}", bytes.len())?;
        for byte in bytes {
            write!(out, " {byte}")?;
        }
        write!(out, " {}", taps.len())?;
        for tap in taps {
            write!(out, " {tap}")?;
        }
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

#[test]
fn every_truncation_and_single_byte_edit_of_both_racks() -> io::Result<()> {
    // Ordinary host tests need no files. CI replays the same cases in Lean.
    let mut cases = std::env::var_os("WAVEGRAPH_LEAN_CASES")
        .map(File::create)
        .transpose()?
        .map(BufWriter::new);

    for (code, taps) in CODE.into_iter().zip(TAPS) {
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

    // Odd counts expose rounding at half gain. Both Q23 rails expose
    // clipping above unity. Replay the software backend's signed counts.
    if let Some(mut out) = cases {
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
