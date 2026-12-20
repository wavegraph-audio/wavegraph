//! Exercise named players at the instrument message boundary.
#![cfg(feature = "phrases")]

use wavegraph::{
    Beat, BeatDuration, Clock,
    MidiMessage::{Control, Off, On},
    Note, Phrase,
    live::{Change, LiveError, Part, Performance, When},
};
use wavegraph_303::INSTRUMENT;
use wavegraph_instrument::Message::{self, ClipControl, EndClip, Midi, Slide};
use wavegraph_sequencer::clip::Event;

fn key(number: u8) -> Note {
    Note {
        number,
        velocity: 127,
    }
}

fn sustained(number: u8, beats: u32) -> Part {
    let length = BeatDuration::whole(beats);
    let phrase = Phrase::new(length)
        .accent(Beat::ZERO, number, length)
        .expect("gate");
    Part::new(&phrase, &INSTRUMENT).expect("bass")
}

fn clock() -> Clock {
    let mut clock = Clock::new(1000, 1);
    clock.set_tempo(120);
    clock
}

#[test]
fn replacement_on_the_bar_leaves_the_other_loop_in_phase() -> Result<(), LiveError> {
    let a = sustained(36, 1);
    let b = sustained(43, 1);
    let other = sustained(48, 3);
    let mut live = Performance::new(clock(), [("bass", &INSTRUMENT), ("other", &INSTRUMENT)])?;
    live.launch("bass", &a, When::Now)?;
    live.launch("other", &other, When::Now)?;
    live.render(1, |_, _, _| {});
    live.launch("bass", &b, When::Bar)?;
    let state = live.status("bass")?;
    assert!(state.active.is_some_and(|part| core::ptr::eq(part, &a)));
    assert!(
        matches!(state.pending,Some((When::Bar,Change::Launch(part))) if core::ptr::eq(part,&b))
    );

    // At 500 frames per beat, the new part takes over at frame 2000.
    // The three-beat player keeps its own downbeats at 1500 and 3000.
    let mut boundary = Vec::new();
    let mut uninterrupted = Vec::new();
    live.render(3000, |frame, name, event| {
        if name == "other" && event == Midi(On(key(48))) {
            uninterrupted.push(frame);
        }
        if frame == 1999 {
            boundary.push(event);
        }
    });
    assert_eq!(boundary, [Midi(Off(36)), EndClip, Midi(On(key(43)))]);
    assert_eq!(uninterrupted, [1499, 2999]);
    let state = live.status("bass")?;
    assert!(state.pending.is_none());
    assert!(state.active.is_some_and(|part| core::ptr::eq(part, &b)));
    Ok(())
}

#[test]
fn an_interrupted_gate_releases_only_when_its_last_owner_lets_go() -> Result<(), LiveError> {
    let part = sustained(36, 4);
    let mut live = Performance::new(clock(), [("bass", &INSTRUMENT)])?;
    let mut output = Vec::new();
    live.launch("bass", &part, When::Now)?;
    live.render(1, |_, _, event| output.push(event));
    live.input("bass", On(key(36)), |event| output.push(event))?;
    live.input("bass", Control(74, 80), |event| output.push(event))?;
    live.stop("bass", When::Beat)?;
    live.render(499, |_, _, _| unreachable!());
    live.render(0, |_, _, _| unreachable!());
    assert!(live.status("bass")?.active.is_some());
    live.render(1, |_, _, event| output.push(event));
    assert!(live.status("bass")?.active.is_none());
    assert_eq!(output, [Midi(On(key(36))), Midi(Control(74, 80)), EndClip]);
    live.input("bass", Off(36), |event| output.push(event))?;
    assert_eq!(output.last(), Some(&Midi(Off(36))));
    Ok(())
}

#[test]
fn stop_mid_gate_releases_the_owned_pitch_and_retires_clip_controls()
-> Result<(), Box<dyn core::error::Error>> {
    // Factory bass parts can strike the new pitch while the old key is down.
    let event = |tick, message| Event { tick, message };
    let phrase = Phrase::from_clip(
        128,
        [
            event(0, Control(74, 100)),
            event(0, On(key(36))),
            event(32, Control(102, 127)),
            event(32, On(key(43))),
            event(32, Off(36)),
            event(128, Off(43)),
        ],
    )?;
    let part = Part::new(&phrase, &INSTRUMENT)?;
    let mut live = Performance::new(clock(), [("bass", &INSTRUMENT)])?;
    live.launch("bass", &part, When::Now)?;
    let mut output = Vec::new();
    live.render(600, |_, _, event| output.push(event));
    assert_eq!(
        output,
        [
            ClipControl(74, 100),
            Midi(On(key(36))),
            ClipControl(102, 127),
            Slide(key(43)),
            Midi(Off(36))
        ]
    );
    live.stop("bass", When::Now)?;
    output.clear();
    live.render(2001, |offset, _, event| {
        assert_eq!(offset, 0);
        output.push(event)
    });
    assert_eq!(output, [Midi(Off(43)), EndClip]);
    Ok(())
}

#[test]
fn rejection_is_atomic_and_new_requests_supersede_or_cancel_old_ones()
-> Result<(), Box<dyn core::error::Error>> {
    let part = sustained(36, 1);
    let tiny = Part::new(
        &Phrase::new(BeatDuration::new(1, 1000).ok_or("short")?),
        &INSTRUMENT,
    )?;
    let rest = Phrase::new(BeatDuration::whole(1));
    let drums = Part::new(&rest, &wavegraph_808::INSTRUMENT)?;
    assert!(matches!(
        Performance::new(clock(), [("a", &INSTRUMENT), ("a", &INSTRUMENT)]),
        Err(LiveError::Name)
    ));
    let mut live = Performance::new(clock(), [("bass", &INSTRUMENT)])?;
    live.launch("bass", &part, When::Bar)?;
    assert_eq!(
        live.launch("bass", &tiny, When::Now),
        Err(LiveError::TooShort)
    );
    assert_eq!(
        live.launch("bass", &drums, When::Now),
        Err(LiveError::Instrument)
    );
    assert_eq!(live.stop("unknown", When::Now), Err(LiveError::Unknown));
    assert!(matches!(
        live.status("bass")?.pending,
        Some((When::Bar, Change::Launch(_)))
    ));
    live.stop("bass", When::Beat)?;
    assert!(matches!(
        live.status("bass")?.pending,
        Some((When::Beat, Change::Stop))
    ));
    live.cancel("bass")?;
    live.render(4000, |_, _, _: Message| unreachable!());
    assert!(live.status("bass")?.active.is_none());
    Ok(())
}
