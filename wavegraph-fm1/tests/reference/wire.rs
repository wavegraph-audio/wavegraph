//! Check v1 acceptance independently of both the encoder and the VM.
//! A changed byte can describe a different valid graph. The expected
//! result is agreement with the grammar, not blanket rejection.

use super::{CODE, TAPS, budget};
use wavegraph_core::bytecode::Resources;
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

fn check(bytes: &[u8], taps: &[u8]) {
    let expected = requirements(bytes, taps);
    assert_eq!(verify(bytes, taps).ok(), expected, "{bytes:?} {taps:?}");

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
}

#[test]
fn every_truncation_and_single_byte_edit_of_both_racks() {
    for (code, taps) in CODE.into_iter().zip(TAPS) {
        for end in 0..code.len() {
            check(&code[..end], &taps);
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
                    check(program, outputs);
                }
            }
            image[index] = old;
        }
    }
}
