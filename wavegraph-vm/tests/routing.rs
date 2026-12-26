//! A disconnected voice can miss a note release while its slot stays bound.

use wavegraph_core::midi::{MidiMessage, Note};
use wavegraph_vm::{Dsp, Error, Event, Port, Process, ProcessContext, Program, VERSION};

const RELEASE: Event<MidiMessage> = Event {
    frame: 0,
    port: 0,
    message: MidiMessage::Off(60),
};

// One-frame blocks expose the held key on each voice's bus. All messages
// arrive at frame zero, so slice order decides which key survives.
#[derive(Clone, Copy)]
struct Voice(u8);

impl Process<MidiMessage, u8> for Voice {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, MidiMessage, u8>) {
        for event in cx.events {
            match event.message {
                MidiMessage::On(note) => self.0 = note.number,
                MidiMessage::Off(key) if key == self.0 => self.0 = 0,
                _ => {}
            }
        }
        cx.outputs[0].fill(self.0);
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

#[test]
fn an_unsupported_reset_reports_that_the_voice_is_still_parked() {
    let active = Program::<1>::decode(&[VERSION, 1, 0, 0, 1]).expect("voice");
    let empty = Program::<0>::decode(&[VERSION]).expect("empty");
    let mut voice = Voice(60);
    let mut table: [&mut dyn Process<MidiMessage, u8>; 1] = [&mut voice];
    let mut patch = active.bind(&mut table).expect("bound");
    let mut reset = None;
    patch
        .replace_with(&empty, 0, |_, node| reset = Some(node.try_reset()))
        .expect("disconnect");
    assert_eq!(reset, Some(false));

    // The host must keep the pending release until the voice runs again.
    let mut batches: [&[_]; 1] = [&[RELEASE]];
    let mut parked = None;
    patch
        .route_events(&mut batches, |_, batch| parked = Some(batch))
        .expect("route");
    assert_eq!(parked, Some(&[RELEASE][..]));
    patch.replace(&active, 1).expect("reconnect");
    let mut bus = [[99]];
    patch
        .render(
            &mut CallsOnly,
            &mut bus,
            &[parked.expect("release")],
            |_, _| Ok(()),
        )
        .expect("resume with pending release");
    assert_eq!(bus, [[0]]);
    assert_eq!(voice.0, 0);
}

#[test]
fn route_stale_releases_without_weakening_render_checks() {
    let solo = Program::<1>::decode(&[VERSION, 1, 1, 0, 1]).expect("voice 1");
    let mut voices = [Voice(60); 4];
    let mut objects = voices.each_mut();
    let mut patch = solo.bind_nodes(&mut objects).expect("bound");
    let release = [RELEASE];
    let playing = [
        RELEASE,
        Event {
            message: MidiMessage::On(Note {
                number: 67,
                velocity: 100,
            }),
            ..RELEASE
        },
    ];
    let mut batches: [&[_]; 4] = [&release, &playing, &[], &release];
    let mut buses = [[99]];

    // Strict render rejects stale destinations before writing a sample.
    assert_eq!(
        patch.render(&mut CallsOnly, &mut buses, &batches, |_, _| Ok(())),
        Err(Error::Event)
    );
    assert_eq!(buses, [[99]]);

    // The host receives only nonempty inactive batches in slot order.
    let mut removed = Vec::new();
    patch
        .route_events(&mut batches, |id, batch| removed.push((id, batch)))
        .expect("route");
    assert_eq!(removed, [(0, &release[..]), (3, &release[..])]);
    assert_eq!(batches, [&[][..], &playing, &[], &[]]);
    patch
        .render(&mut CallsOnly, &mut buses, &batches, |_, _| Ok(()))
        .expect("active events");
    assert_eq!(buses, [[67]]);

    // Routing does not silently discard invalid events for a called voice.
    let late = [Event {
        frame: 1,
        ..RELEASE
    }];
    batches[1] = &late;
    patch
        .route_events(&mut batches, |_, _| unreachable!())
        .expect("still active");
    assert_eq!(
        patch.render(&mut CallsOnly, &mut buses, &batches, |_, _| Ok(())),
        Err(Error::Event)
    );
}

#[test]
fn oversized_tables_fail_before_removing_any_batch() {
    let empty = Program::<0>::decode(&[VERSION]).expect("empty");
    let mut voices = [Voice(60); 257];
    let mut objects = voices.each_mut();
    let mut batches: [&[_]; 257] = [&[]; 257];
    batches[0] = &[RELEASE];
    batches[255] = &[RELEASE];
    let original = batches;

    // Check both the bound table extent and the byte-sized ID space.
    for (slots, count) in [(1, 2), (257, 257)] {
        let patch = empty.bind_nodes(&mut objects[..slots]).expect("bound");
        assert_eq!(
            patch.route_events(&mut batches[..count], |_, _| unreachable!()),
            Err(Error::Event)
        );
        assert_eq!(batches, original);
    }
    let patch = empty.bind_nodes(&mut objects).expect("bound");
    let mut removed = Vec::new();
    patch
        .route_events(&mut batches[..256], |id, _| removed.push(id))
        .expect("last slot");
    assert_eq!(removed, [0, 255]);
}

#[test]
fn retire_once_in_old_call_order_only_after_a_successful_switch() {
    let full = Program::<4>::decode(&[VERSION, 1, 3, 0, 1, 1, 1, 0, 1, 1, 2, 0, 1, 1, 0, 0, 1])
        .expect("3, 1, 2, 0");
    let pair = Program::<2>::decode(&[VERSION, 1, 0, 0, 1, 1, 1, 0, 1]).expect("0, 1");
    let mismatch = Program::<1>::decode(&[VERSION, 1, 0, 0, 0]).expect("missing outlet");
    let mut voices = [Voice(60), Voice(61), Voice(62), Voice(63)];
    let mut objects = voices.each_mut();
    let mut patch = full.bind_nodes(&mut objects).expect("bound");
    let mut buses = [[0]; 4];

    // Failure must preserve both the schedule and every voice.
    assert_eq!(
        patch.replace_with(&pair, 1, |_, _| unreachable!()),
        Err(Error::Buffers)
    );
    assert_eq!(
        patch.replace_with(&mismatch, 4, |_, _| unreachable!()),
        Err(Error::Ports)
    );
    patch
        .render(&mut CallsOnly, &mut buses, &[], |_, _| Ok(()))
        .expect("original");
    assert_eq!(buses, [[63], [61], [62], [60]]);

    // Ordinary replacement parks both omitted voices for later resumption.
    patch.replace(&pair, 2).expect("park");
    patch.replace(&full, 4).expect("resume");
    patch
        .render(&mut CallsOnly, &mut buses, &[], |_, _| Ok(()))
        .expect("resumed");
    assert_eq!(buses, [[63], [61], [62], [60]]);

    // Explicit retirement silences exactly the two disconnected voices.
    let mut removed = Vec::new();
    patch
        .replace_with(&pair, 2, |id, voice| {
            removed.push((id, voice.0));
            voice.0 = 0;
        })
        .expect("retire");
    assert_eq!(removed, [(3, 63), (2, 62)]);
    patch
        .replace_with(&pair, 2, |_, _| unreachable!())
        .expect("unchanged");
    patch
        .render(&mut CallsOnly, &mut buses, &[], |_, _| Ok(()))
        .expect("reordered");
    assert_eq!(&buses[..2], &[[60], [61]]);
    patch
        .replace_with(&full, 4, |_, _| unreachable!())
        .expect("restore");
    patch
        .render(&mut CallsOnly, &mut buses, &[], |_, _| Ok(()))
        .expect("restored");
    assert_eq!(buses, [[0], [61], [0], [60]]);
}
