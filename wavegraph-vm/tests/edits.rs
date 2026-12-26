//! Replay each real VM edit in wavegraph-lean/Conformance.lean. Observe
//! removal in the old call order, returned messages in slot order, and
//! delivery in the surviving schedule's call order.

use core::cell::{Cell, RefCell};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
};
use wavegraph_vm::{Dsp, Error, Event, Port, Process, ProcessContext, Program, VERSION};

/// Keep the slot and count even for an empty batch. Two messages at one
/// frame can address different inlets and must retain their slice order.
fn record(trace: &mut Vec<u8>, id: u8, events: &[Event<u8>]) {
    trace.extend([id, u8::try_from(events.len()).expect("short batch")]);
    for event in events {
        trace.extend([
            u8::try_from(event.frame).expect("short block"),
            u8::try_from(event.port).expect("two inlets"),
            event.message,
        ]);
    }
}

fn table(batches: &[&[Event<u8>]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (id, events) in (0..=u8::MAX).zip(batches) {
        record(&mut bytes, id, events);
    }
    bytes
}

struct Probe<'a> {
    id: u8,
    reset: &'a Cell<Option<u8>>,
    delivered: &'a RefCell<Vec<u8>>,
}

impl Process<u8, u8> for Probe<'_> {
    fn inlets(&self) -> &[Port] {
        &[Port::Message, Port::Message]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn try_reset(&mut self) -> bool {
        self.reset.set(Some(self.id));
        true
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, u8, u8>) {
        record(&mut self.delivered.borrow_mut(), self.id, cx.events);
        cx.outputs[0].fill(self.id);
    }
}

struct CallsOnly;

impl Dsp<u8> for CallsOnly {
    fn gain(&mut self, _: &[u8], _: u8, _: &mut [u8]) {
        unreachable!()
    }

    fn mix(&mut self, _: &[u8], _: &[u8], _: &mut [u8]) {
        unreachable!()
    }
}

fn code(ids: &[u8]) -> Vec<u8> {
    let mut bytes = vec![VERSION];
    for &id in ids {
        bytes.extend([1, id, 0, 1]);
    }
    bytes
}

fn field(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    write!(out, " {}", bytes.len())?;
    for byte in bytes {
        write!(out, " {byte}")?;
    }
    Ok(())
}

fn check(
    out: &mut Option<BufWriter<File>>,
    slots: usize,
    available: usize,
    old: &[u8],
    candidate: &[u8],
    pending: &[&[Event<u8>]],
    expected: Result<(), Error>,
) -> io::Result<()> {
    // Each probe records its own identity, independently of the slot
    // reported by the callback. Use plain bind to exercise dyn Process.
    let reset = Cell::new(None);
    let delivered = RefCell::new(Vec::with_capacity(128));
    let mut probes: Vec<_> = (0..=u8::MAX)
        .take(slots)
        .map(|id| Probe {
            id,
            reset: &reset,
            delivered: &delivered,
        })
        .collect();
    let mut objects: Vec<_> = probes
        .iter_mut()
        .map(|p| -> &mut dyn Process<u8, u8> { p })
        .collect();
    let vm_error = |err| io::Error::other(format!("unexpected VM error {err:?}"));
    let before = Program::<8>::decode(old).map_err(vm_error)?;
    let after = Program::<8>::decode(candidate).map_err(vm_error)?;
    let mut patch = before.bind(&mut objects).map_err(vm_error)?;

    let mut retired = Vec::new();
    let result = patch.replace_with(&after, available, |id, processor| {
        assert!(processor.try_reset());
        assert_eq!(reset.take(), Some(id));
        retired.push(id);
    });
    assert_eq!(result, expected);
    if result.is_err() {
        assert!(retired.is_empty());
    }
    let status = match result {
        Ok(()) => 0,
        Err(Error::Buffers) => 1,
        Err(Error::Object) => 2,
        Err(Error::Ports) => 3,
        _ => unreachable!(),
    };

    // Route after rejection too. Any partial switch would change the
    // retained table or the trace observed by the original processors.
    let mut kept = pending.to_vec();
    let mut returned = Vec::new();
    patch
        .route_events(&mut kept, |id, events| record(&mut returned, id, events))
        .map_err(vm_error)?;
    patch
        .render(&mut CallsOnly, &mut [[0; 3]; 8], &kept, |_, e| Err(e))
        .map_err(vm_error)?;

    if let Some(out) = out {
        write!(out, "edit {slots} {available}")?;
        field(out, old)?;
        field(out, candidate)?;
        field(out, &table(pending))?;
        write!(out, " {status}")?;
        field(out, &retired)?;
        field(out, &returned)?;
        field(out, &table(&kept))?;
        field(out, &delivered.borrow())?;
        writeln!(out)?;
    }
    Ok(())
}

#[test]
fn replay_live_edits() -> io::Result<()> {
    let mut out = std::env::var_os("WAVEGRAPH_LEAN_EDITS")
        .map(File::create)
        .transpose()?
        .map(BufWriter::new);
    let messages: Vec<_> = (0..=u8::MAX)
        .map(|id| {
            [(0, 1, id), (0, 0, !id), (2, 1, id ^ 128)].map(|(frame, port, message)| Event {
                frame,
                port,
                message,
            })
        })
        .collect();

    // Each slot has independent old, new, and queued bits. Exhaust all
    // 2^9 combinations, including both empty programs and reordered calls.
    let subset = |order: [u8; 3], mask: u8| {
        code(
            &order
                .into_iter()
                .filter(|id| mask & (1 << id) != 0)
                .collect::<Vec<_>>(),
        )
    };
    for old in 0..8 {
        for next in 0..8 {
            for queued in 0_u8..8 {
                let pending = [0, 1, 2].map(|i| {
                    if queued & (1 << i) == 0 {
                        &[][..]
                    } else {
                        &messages[i][..]
                    }
                });
                check(
                    &mut out,
                    3,
                    3,
                    &subset([2, 0, 1], old),
                    &subset([1, 0, 2], next),
                    &pending,
                    Ok(()),
                )?;
            }
        }
    }

    // Cross word boundaries in the VM's 256-bit call set. A missing
    // trailing batch still produces a call with an empty input list.
    let mut sparse: [&[Event<u8>]; 256] = [&[]; 256];
    for i in [0, 31, 32, 127, 128, 254, 255] {
        sparse[i] = &messages[i];
    }
    let a = code(&[255, 32, 127, 0, 31]);
    let b = code(&[128, 31, 254, 32]);
    check(&mut out, 256, 8, &a, &b, &sparse, Ok(()))?;
    check(&mut out, 256, 8, &b, &a, &sparse[..32], Ok(()))?;

    // All three candidates decode. The host rejects each at replacement.
    let old = code(&[2, 0]);
    for (buses, next, error) in [
        (2, code(&[0, 1, 2]), Error::Buffers),
        (3, code(&[1, 3]), Error::Object),
        (3, vec![VERSION, 1, 1, 0, 2], Error::Ports),
    ] {
        check(&mut out, 3, buses, &old, &next, &sparse[..3], Err(error))?;
    }
    if let Some(out) = &mut out {
        out.flush()?;
    }
    Ok(())
}
