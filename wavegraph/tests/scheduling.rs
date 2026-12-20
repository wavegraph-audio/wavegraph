//! Compare a scheduled MIDI slide with the same glide played directly on a TB-303.

use wavegraph_core::sample::I24;
use wavegraph_core::{
    Event, ProcessContext,
    midi::{
        MidiMessage::{Control, Off, On},
        Note,
    },
};
use wavegraph_instrument::{Instrument, Message, Message::Midi};
use wavegraph_sequencer::{Beat, Clock, Scheduler, Timed};

const RATE: u32 = 44_100;
const ROOT: Note = Note {
    number: 36,
    velocity: 116,
};
const FIFTH: Note = Note {
    number: 43,
    velocity: 90,
};
const FRAMES: usize = 8_820;

// At 120 BPM one beat lasts 60/120 seconds. Its first triplet spans
// 44,100 x (60/120) x (1/3) = 7,350 frames, independent of the scheduler.
const CHANGE: usize = 7_350;

fn event(frame: usize, message: Message) -> Event<Message> {
    Event {
        frame,
        port: 0,
        message,
    }
}

fn render(voice: &mut dyn Instrument, samples: &mut [I24], events: &[Event<Message>]) {
    voice.process(&mut ProcessContext {
        frames: samples.len(),
        inputs: &[],
        outputs: &mut [samples],
        events,
        emit: &mut Err,
    });
}

fn reference(transition: Message) -> Vec<I24> {
    let mut voice = wavegraph_303::INSTRUMENT
        .instantiate(RATE, &[])
        .expect("303");
    let mut samples = vec![I24::SILENCE; FRAMES];
    let events = [event(0, Midi(On(ROOT))), event(CHANGE, transition)];
    render(&mut *voice, &mut samples, &events);
    samples
}

#[test]
fn triplet_slide_sounds_identical_inside_a_block_and_on_its_boundary() {
    // A fresh attack must change the PCM for this fixture to detect a
    // prematurely closed gate or a lost slide controller.
    let slide = reference(Message::Slide(FIFTH));
    let attack = reference(Midi(On(FIFTH)));
    assert!(slide[..CHANGE] == attack[..CHANGE]);
    assert!(slide[CHANGE..] != attack[CHANGE..]);

    // Strike the new pitch while the old gate and slide switch are both open.
    let at = Beat::new(1, 3).expect("triplet");
    let events = [
        Timed::new(Beat::ZERO, Midi(On(ROOT))),
        Timed::new(at, Midi(Control(102, 127))),
        Timed::new(at, Midi(On(FIFTH))),
        Timed::new(at, Midi(Off(ROOT.number))),
        Timed::new(at, Midi(Control(102, 0))),
    ];

    // 7,350 = 57 x 128 + 54 = 50 x 147. A boundary belongs to the next block.
    for (frames, block, offset) in [(128, 57, 54), (147, 50, 0)] {
        let mut clock = Clock::new(RATE, 1);
        clock.set_tempo(120);
        let mut scheduler = Scheduler::new(clock, &events).expect("ordered phrase");
        let mut voice = wavegraph_303::INSTRUMENT
            .instantiate(RATE, &[])
            .expect("303");
        let mut samples = vec![I24::SILENCE; FRAMES];
        let mut buffer = [event(0, Message::Reset); 4];
        for (index, chunk) in samples.chunks_mut(frames).enumerate() {
            let inputs = scheduler
                .render_into(chunk.len(), 0, &mut buffer)
                .expect("space for a complete slide");
            if index == block {
                assert_eq!(inputs.len(), 4);
                for (input, timed) in inputs.iter().zip(&events[1..]) {
                    assert_eq!(*input, event(offset, timed.value));
                }
            }
            render(&mut *voice, chunk, inputs);
        }

        assert!(scheduler.remaining().is_empty());
        let mismatch = samples.iter().zip(&slide).position(|(a, b)| a != b);
        assert_eq!(
            mismatch, None,
            "first differing PCM frame at block size {frames}"
        );
    }
}
