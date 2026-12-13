# wavegraph-sequencer

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Allocation-free clip playback, transport and arrangements shared by WaveGraph
hosts. `no_std`, with no allocator and no unsafe code.

The host owns musical tracks, clip and edit storage, instrument bindings, and
event delivery. The sequencer owns playback cursors, note ownership, rational
timing, quantized scene launches and recorded arrangements. Factory content
continues to live in `wavegraph-patterns`; flash formats and UI state belong to
the application using them.

## Playback components

- `clip::Cursor<Edit>` owns one clip's tick, event index and latched step edit.
  It borrows a `clip::Source` when advancing, so packed flash clips and desktop
  vectors use the same traversal and event ordering.
- `clip::Notes<Tag, N>` remembers the written and sounding pitches owned by
  that clip. Transposition changes do not change which note its release ends.
  `clip::Suppressed` pairs original note-offs with factory note-ons replaced by
  edits, including releases in later steps.
- `drum::DrumEdit` describes one voice in one sixteenth. It can inherit the
  original performance, erase every strike on that voice, or play one hit at
  the chosen velocity. `drum::DrumStep<N>` groups the edits in kit order.
  The kit resolves MIDI note aliases, and the host addresses the clip and step.
- `song::Jam<Scene>` records control intentions, while `song::Player<Scene>`
  commits them on audio downbeats. Its cumulative `Progress` travels with the
  accepted audio block, so missed display updates do not lose a launch or take.

These values belong to musical tracks and can be stored directly or attached
through `wavegraph_core::component::ComponentStore`. The host chooses its track
IDs and resolves each track's instrument before delivering events.

An articulation adapter implements `clip::Playback`. It reconciles the outgoing
and incoming step, applies original MIDI events, then emits edited events. This
keeps gate and slide conventions explicit: the desktop's outgoing slides and
half-step edit gates coexist with the FM-1's incoming slides and generated
three-quarter-step gates. Both use the same cursor and ownership components.

## Audio clock

The rational clock uses 32 ticks per quarter note. Drive it from the audio
callback and attach the returned frame offsets to normal WaveGraph messages:

```rust
use wavegraph_sequencer::Clock;

let mut clock = Clock::new(24_000_000, 544);
clock.set_tempo(122);
let mut frame = 0;
let frames = 128;
while frame < frames {
    if clock.take_tick() {
        // Advance the host's track players and emit their events at `frame`.
    }
    frame += clock.advance(frames - frame);
}
```

Tempo changes preserve fractional time. A host can pause by leaving the clock
and players untouched, or restart explicitly. Playback advances by spans ending
at the next event tick, without walking every audio sample.

## Scenes and takes

A host implements `song::Scene` for its copyable rack snapshot. The FM-1 uses
its existing two-byte packed scene; a desktop host can address its full set of
tracks. The shared arrangement stores four scene memories and a take of up to
32 bars, with one launch nibble per bar and an opening snapshot.

The last launch queued before a downbeat wins. Recording captures the launch
that actually plays. Looping restores the take's opening snapshot; a live
scene override takes precedence until the next recorded launch. Stop/start
generations cancel requests from old runs, while a pause can preserve the
clock and arrangement position.

Hosts supply the storage format and schedule UI-to-audio snapshots. The FM-1
keeps its saved bank encoding, and WG-338 imports and exports the same scene
and take payload through its existing bank-sync adapter.

See the [API documentation](https://docs.rs/wavegraph-sequencer/) for clip-source
adapters and the shared scene/take state machine.

## Musical track and instrument IDs

Hosts can use `track::TrackId` for a project's one-based musical track number.
A track keeps its ID when its assigned instrument changes. `track::InstrumentId`
identifies an instrument by its stable kind and a one-based serial, for example
`tb303.1`, `tb303.2`, or `tr909.1`. Use `InstrumentId::parse` for canonical
IDs and `InstrumentId::parse_saved` when importing a project that may
contain older IDs such as `tb303_1`. A project editor can keep one
`track::InstanceCounter` per kind. Save its last issued number with the rack,
including when the user deletes the highest-numbered instance. Moving an
instance preserves its ID. Duplicating it allocates the next serial. Restoring
an instance from storage or undo uses the saved ID.

## License

Licensed under either the Apache License, Version 2.0, or the MIT License,
at your option.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-sequencer?logo=rust
[crate]: https://crates.io/crates/wavegraph-sequencer
[docs-badge]: https://docs.rs/wavegraph-sequencer/badge.svg
[docs]: https://docs.rs/wavegraph-sequencer/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-sequencer.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-sequencer.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
