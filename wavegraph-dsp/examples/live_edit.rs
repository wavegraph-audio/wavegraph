//! Disconnect one of two PCM voices while its stop event is queued.
//! Run with `cargo run -p wavegraph-dsp --example live_edit`.
//!
//! This offline host renders two frames at a time. Each clip counts up
//! so a repeated, skipped, or restarted frame is visible in the output.
//! Both programs and the two borrowed clips outlive the patch.

#![forbid(unsafe_code)]

use wavegraph_core::sample::{FromSample, I24};
use wavegraph_dsp::{
    Event, Process,
    bytecode::{Error, Program, VERSION},
    dsp::Software,
};
use wavegraph_voices::pcm::{Message, OneShot};

fn clip(bytes: &[u8]) -> OneShot<'_> {
    OneShot::from_pcm16le(bytes).expect("the example clips contain complete PCM16 frames")
}

fn play() -> Result<(), Error> {
    // Each CALL consumes no signal inputs and produces one mono block.
    // After slot 0 leaves, slot 1 moves from bus 1 to bus 0 but retains
    // its clip cursor and its address in the event table.
    let pair = Program::<2>::load(&[VERSION, 1, 0, 0, 1, 1, 1, 0, 1], &[0, 1])?;
    let solo = Program::<1>::load(&[VERSION, 1, 1, 0, 1], &[0])?;
    let mut a = clip(&[10, 0, 20, 0, 30, 0, 40, 0]);
    let mut b = clip(&[1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7, 0, 8, 0]);
    let mut voices: [&mut dyn Process<Message, I24>; 2] = [&mut a, &mut b];
    let mut patch = pair.bind(&mut voices)?;
    let mut buses = [[I24::SILENCE; 2]; 2];

    // Trigger both clips on the block boundary. Convert the expected
    // PCM16 counts to Q23 so the comparisons include every output bit.
    let pcm = |words: [i16; 2]| words.map(I24::from_sample);
    let event = |frame, message| Event {
        frame,
        port: 0,
        message,
    };
    let start = [event(0, Message::Trigger)];
    patch.render(&mut Software, &mut buses, &[&start, &start], |_, e| Err(e))?;
    assert_eq!(buses, [pcm([10, 20]), pcm([1, 2])]);

    // The stop for slot 0 arrived before the edit. This host retires
    // removed one-shots, so the reset stops playback even though the
    // new program has no CALL that could deliver the message.
    let stop = [event(0, Message::Stop)];
    let mut pending: [&[_]; 2] = [&stop, &[]];
    let mut retired = None;
    patch.replace_with(&solo, buses.len(), |slot, processor| {
        retired = Some((slot, processor.try_reset()));
    })?;
    assert_eq!(retired, Some((0, true)));

    // Only a confirmed reset makes this particular stop redundant.
    // A host parking a voice would need to keep its pending release.
    let mut returned = None;
    patch.route_events(&mut pending, |slot, batch| returned = Some((slot, batch)))?;
    assert_eq!(returned, Some((0, &stop[..])));
    patch.render(&mut Software, &mut buses, &pending, |_, e| Err(e))?;
    assert_eq!(buses[0], pcm([3, 4]));

    // Reconnecting without a trigger must leave slot 0 silent. A frozen
    // cursor would resume with 30 and 40. Slot 1 keeps counting.
    patch.replace(&pair, buses.len())?;
    patch.render(&mut Software, &mut buses, &[], |_, e| Err(e))?;
    assert_eq!(buses, [pcm([0, 0]), pcm([5, 6])]);

    // Trigger on the second frame. The reset retained the clip itself.
    let restart = [event(1, Message::Trigger)];
    patch.render(&mut Software, &mut buses, &[&restart], |_, e| Err(e))?;
    assert_eq!(buses, [pcm([0, 10]), pcm([7, 8])]);
    Ok(())
}

fn main() -> Result<(), Error> {
    play()?;
    println!("The retained voice played all eight frames. The retired voice waited for a trigger.");
    Ok(())
}

#[test]
fn a_queued_stop_survives_removal_without_interrupting_the_other_voice() -> Result<(), Error> {
    play()
}
