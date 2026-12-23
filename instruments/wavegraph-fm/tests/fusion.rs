//! Compare the fused FM graph with the original instrument at the FM-1 clock.

use wavegraph_core::{Event, Process, ProcessContext, sample::I24};
use wavegraph_fm::{Fm, Message, Patch, Ratio, Tuning};

#[test]
fn factory_voices_keep_feedback_through_edits_and_reset_it_on_steal() {
    let tuning = Tuning::new(24_000_000, 544).expect("FM-1 sample clock");
    let at = |frame, message| Event {
        frame,
        port: 0,
        message,
    };
    let on = |note, velocity| Message::NoteOn { note, velocity };

    // Signed 24-bit checkpoints from the handwritten voice at 0e28031d1,
    // in factory order. Anchor the attack, restored index, live retune,
    // stolen voice, and release so both comparison runs cannot drift together.
    let expected = [
        [678_682, -654_059, 2_753_905, 450_051, 1_063_662],
        [1_924_488, 53_268, 5_028_866, 2_479_129, -2_437_083],
        [-142_173, 973_639, 2_752_933, 2_629_115, 1_573_245],
        [919_746, -206_159, 3_143_858, 1_885_957, 2_822_422],
    ];
    for ((name, patch), pcm) in Patch::PRESETS.into_iter().zip(expected) {
        let edit = Patch {
            ratio: Ratio::Three,
            feedback: 127,
            ..patch
        };
        let play = |first_velocity, index| {
            // Stagger the keys across a 128-frame boundary. A zero-velocity
            // first note leaves one slot free when the fifth key arrives.
            let events = [
                at(0, Message::Patch(patch)),
                at(0, on(43, first_velocity)),
                at(31, on(55, 88)),
                at(127, on(60, 115)),
                at(128, on(64, 72)),
                at(191, Message::Patch(Patch { index, ..patch })),
                at(287, Message::Patch(patch)),
                at(511, Message::Patch(edit)),
                at(512, on(72, 111)),
                at(680, Message::NoteOff(55)),
                at(713, Message::NoteOff(72)),
            ];
            let mut out = [I24::default(); 2048];
            Fm::new(&tuning).process(&mut ProcessContext {
                frames: out.len(),
                inputs: &[],
                outputs: &mut [&mut out],
                events: &events,
                emit: &mut Err,
            });
            out
        };

        // Zero index disconnects the modulator from the carrier. It must
        // keep advancing its phase and feeding back its raw sine sample.
        // Restoring the index should immediately recover the uninterrupted mix.
        let chord = play(105, patch.index);
        let muted = play(105, 0);
        assert_ne!(&muted[191..287], &chord[191..287], "{name}");
        assert_eq!(&muted[287..], &chord[287..], "{name}");

        // Replacing the oldest note must sound exactly like assigning a
        // fresh voice, even one frame after retuning the held oscillators.
        let free = play(0, patch.index);
        assert_ne!(&chord[..512], &free[..512], "{name}");
        assert_eq!(&chord[512..], &free[512..], "{name}");

        let actual = [188, 287, 511, 513, 2047].map(|i| chord[i].inner());
        assert_eq!(actual, pcm, "{name}");
    }
}
