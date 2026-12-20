//! Clip metadata shared by two running samplers.

use wavegraph_core::sample::{I24, Sample};
use wavegraph_core::{
    Event, Process,
    bytecode::VERSION,
    component::{ComponentStore, ComponentStoreMut, ComponentTable},
    midi::Note,
};
use wavegraph_dsp::{bytecode::Program, dsp::Software};
use wavegraph_sampler::{Clip, PitchedMessage, PitchedSampler};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Deck {
    A,
    B,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ClipId(u8);

fn selected_peak(
    deck: Deck,
    selected: &impl ComponentStore<Deck, ClipId>,
    peaks: &impl ComponentStore<ClipId, u16>,
) -> Option<u16> {
    peaks.get(*selected.get(deck)?).copied()
}

fn event(message: PitchedMessage) -> Event<PitchedMessage> {
    Event {
        frame: 0,
        port: 0,
        message,
    }
}

#[test]
fn decks_share_clip_analysis_across_selection_changes() {
    let recording = [100_i16, 200, 300, 400];
    let pcm = recording.map(i16::to_le_bytes);
    let other_pcm = [-100_i16, -200].map(i16::to_le_bytes);
    let bank = [pcm.as_flattened(), other_pcm.as_flattened()]
        .map(|bytes| Clip::from_pcm16le(bytes, 44_100, 60).expect("valid clip"));
    let mut a = PitchedSampler::new(&bank, 44_100).expect("nonempty bank");
    let mut b = a.clone();
    let code = [
        VERSION, 1, 0, 0, 1, // Call deck A with no signal inputs and one mono output.
        1, 1, 0, 1, // Call deck B with the same ports.
    ];
    let program = Program::<2, 1>::decode(&code).expect("two calls");
    let mut nodes: [&mut dyn Process<PitchedMessage, I24>; 2] = [&mut a, &mut b];
    let mut patch = program.bind(&mut nodes).expect("matching ports");
    let mut render = |events: &[&[Event<PitchedMessage>]]| {
        let mut buses = [[I24::default(); 2]; 2];
        patch
            .render(&mut Software, &mut buses, events, |_, e| Err(e))
            .expect("valid block");
        buses.map(|bus| bus.map(Sample::to_sample::<i16>))
    };

    let recorded = ClipId(0);
    let other = ClipId(1);
    let mut selected = ComponentTable::<Deck, ClipId, 2>::new();
    let mut peaks = ComponentTable::<ClipId, u16, 1>::new();
    let peak = recording
        .into_iter()
        .map(i16::unsigned_abs)
        .max()
        .expect("four samples");
    for deck in [Deck::A, Deck::B] {
        assert_eq!(selected.insert(deck, recorded), Ok(None));
        assert_eq!(selected_peak(deck, &selected, &peaks), None);
    }

    let strike = [event(PitchedMessage::NoteOn(Note {
        number: 60,
        velocity: 127,
    }))];
    assert_eq!(render(&[&strike]), [[100, 200], [0, 0]]);
    let slot = selected.get_mut(Deck::A).expect("active sampler");
    *slot = other;
    // Selection affects the next strike. The sounding voice finishes the recording.
    assert_eq!(
        render(&[&[event(PitchedMessage::Select(slot.0))]]),
        [[300, 400], [0, 0]]
    );
    // A pending analysis completes against the clip it read.
    assert_eq!(peaks.insert(recorded, peak), Ok(None));
    assert_eq!(selected_peak(Deck::A, &selected, &peaks), None);
    assert_eq!(selected_peak(Deck::B, &selected, &peaks), Some(400));
    assert_eq!(render(&[&strike, &strike]), [[-100, -200], [100, 200]]);
    assert_eq!(
        render(&[&[event(PitchedMessage::Select(recorded.0))]]),
        [[0, 0], [300, 400]]
    );
    *selected.get_mut(Deck::A).expect("active sampler") = recorded;
    assert_eq!(selected_peak(Deck::A, &selected, &peaks), Some(400));
    assert_eq!(selected_peak(Deck::B, &selected, &peaks), Some(400));
}
