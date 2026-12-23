//! Check the fused voice through live changes to the scan clock and bank.

use wavegraph_core::{Event, Process, ProcessContext, Tuning, sample::I24};
use wavegraph_wavetable::{Adsr, FACTORY_BANKS, Message, Mode, Scan, Wavetable};

#[test]
fn switching_banks_preserves_the_motion_of_held_and_released_notes() {
    let tuning = Tuning::new(24_000_000, 544).expect("FM-1 sample clock");
    let mut voice = Wavetable::new(&tuning, &FACTORY_BANKS).expect("packed banks");
    let pcm = play(&mut voice);

    // Signed 24-bit checkpoints from the handwritten voice at a4e186453.
    // Bracket the bank switches to catch a stale borrow or a phase reset.
    let frames = [87, 127, 128, 240, 285, 335, 447, 448, 519, 581, 582, 767];
    assert_eq!(
        frames.map(|i| pcm[i].inner()),
        [
            4_139, 26_491, -55_916, -92_299, -143_243, -248_387, -970_244, 686_446, 403_438,
            -36_388, -252_404, 156_410
        ]
    );

    #[cfg(feature = "compact")]
    {
        use wavegraph_wavetable::{Bank, COMPACT_BANKS};

        // WTD1 stores the same cycles. The first two banks also need the
        // organ velocity curve, which lives outside the compressed data.
        let mut banks = COMPACT_BANKS.map(|data| Bank::from_delta12(data).expect("WTD1"));
        for organ in &mut banks[..2] {
            *organ = organ.with_organ_response();
        }
        let mut compact = Wavetable::from_delta_banks(&tuning, &banks).expect("delta banks");
        assert_eq!(play(&mut compact), pcm);
    }
}

fn play(voice: &mut impl Process<Message, I24>) -> [I24; 768] {
    let at = |frame, message| Event {
        frame,
        port: 0,
        message,
    };
    let on = |note, velocity| Message::NoteOn { note, velocity };
    let scan = |mode| {
        Message::Scan(Scan {
            mode,
            start: 109,
            end: 8,
            travel_ms: 2,
        })
    };

    // At the FM-1 clock a 2 ms traversal rounds to 88 samples. The first
    // key has reversed by frame 128, while the second is still outbound.
    let events = [
        at(0, scan(Mode::PingPong)),
        at(0, on(52, 95)),
        at(71, on(79, 115)),
        at(128, Message::Bank(1)),
        at(224, scan(Mode::OneShot)),
        at(256, scan(Mode::Smooth)),
        at(285, Message::Bank(2)),
        at(335, scan(Mode::Stepped)),
        // Move from a static frame into a 4 ms attack. Switch to the
        // vowel bank during that attack, then back to the first organ
        // while both position envelopes are releasing.
        at(
            391,
            Message::PositionEnvelope(Adsr {
                attack_us: 4_000,
                release_us: 8_000,
                ..Adsr::GATE
            }),
        ),
        at(391, scan(Mode::Envelope)),
        at(448, Message::Bank(3)),
        at(520, Message::NoteOff(52)),
        at(553, Message::NoteOff(79)),
        at(582, Message::Bank(0)),
    ];

    let mut out = [I24::default(); 768];
    voice.process(&mut ProcessContext {
        frames: out.len(),
        inputs: &[],
        outputs: &mut [&mut out],
        events: &events,
        emit: &mut Err,
    });
    out
}
