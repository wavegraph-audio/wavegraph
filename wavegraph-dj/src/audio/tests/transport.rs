use super::*;

#[test]
fn first_attack_cues_the_idle_deck_without_a_bpm_and_respects_a_doubles_manual_cue() {
    use crate::analysis::AnalysisPool;
    use wavegraph_core::component::ComponentStore;

    let state = Shared::default();
    let mut storage = Default::default();
    let mut graph = Graph::new(&mut storage);
    let (mut writer, clip) = Clip::channel();
    writer
        .append(pack(&[[0; 2]; CHUNK_FRAMES]))
        .expect("silent intro");
    let pool = AnalysisPool::new().expect("analysis workers");
    let analysis = pool.track(clip.clone());
    let tempo: &Arc<DetectedTempo> = analysis.get(clip.as_ref()).expect("tempo component");
    graph.apply(
        Command::Deck(0, Transport::Load(clip, Some(tempo.clone()))),
        &state,
    );
    graph.apply(Command::InstantDouble(0), &state);
    for command in [
        Transport::Seek(120),
        Transport::Cue(true),
        Transport::Cue(false),
    ] {
        graph.apply(Command::Deck(1, command), &state);
    }

    let mut attack = [[0; 2]; 768];
    attack[73..].fill([8192, -8192]);
    writer.append(pack(&attack)).expect("first attack");
    pool.wake();
    let deadline = Instant::now() + Duration::from_secs(5);
    while tempo.first_transient().is_none() {
        assert!(
            Instant::now() < deadline,
            "first attack was never published"
        );
        thread::sleep(Duration::from_millis(1));
    }
    let onset = CHUNK_FRAMES + 73;
    assert_eq!(tempo.first_transient(), Some(onset));
    assert_eq!(tempo.snapshot(), (None, false));
    for id in 0..2 {
        graph.apply(Command::RefreshCue(id), &state);
    }
    assert_eq!(state.position(0).cue, Some(onset));
    assert!(state.position(0).at_cue());
    assert_eq!(state.position(1).cue, Some(120));
    assert!(state.position(1).at_cue());
    graph.apply(Command::Fade(0), &state);
    graph.apply(Command::Deck(0, Transport::TogglePlayback), &state);
    assert_eq!(render_block(&mut graph, &state)[0], [8192 << 8, -8192 << 8]);
}

#[test]
fn cached_onset_waits_for_pcm_and_never_moves_a_playing_or_rewound_deck() {
    use core::num::NonZeroU16;

    let state = Shared::default();
    let mut storage = Default::default();
    let mut graph = Graph::new(&mut storage);
    let (mut writer, clip) = Clip::channel();
    writer
        .append(pack(&[[0; 2]; CHUNK_FRAMES]))
        .expect("first page");
    let onset = CHUNK_FRAMES + 50;
    let tempo = Arc::new(DetectedTempo::fixed(
        NonZeroU16::new(1200).expect("tempo"),
        Some(onset),
    ));
    graph.apply(
        Command::Deck(0, Transport::Load(clip.clone(), Some(tempo.clone()))),
        &state,
    );
    graph.apply(Command::InstantDouble(0), &state);
    assert_eq!(state.position(0).cue, Some(0));
    graph.apply(Command::Deck(0, Transport::TogglePlayback), &state);
    render_block(&mut graph, &state);
    graph.apply(Command::Deck(1, Transport::Rewind), &state);
    graph.apply(Command::Deck(1, Transport::Cue(true)), &state);

    writer
        .append(pack(&[[4096; 2]; 512]))
        .expect("cached onset is now playable");
    graph.apply(Command::RefreshCue(0), &state);
    graph.apply(Command::RefreshCue(1), &state);
    assert_eq!(state.position(0).cue, Some(onset));
    assert!(state.position(0).playing);
    assert_eq!(state.position(0).frame, FRAMES);
    // Releasing a held audition returns to where it began, even if the
    // transient became playable under the finger.
    assert_eq!(state.position(1).cue, Some(0));
    graph.apply(Command::Deck(1, Transport::Cue(false)), &state);
    assert_eq!(state.position(1).frame, 0);
    assert_eq!(state.position(1).cue, Some(onset));
    graph.apply(Command::Deck(1, Transport::Cue(true)), &state);
    graph.apply(Command::RefreshCue(1), &state);
    assert_eq!(state.position(1).cue, Some(0));
    graph.apply(Command::Deck(0, Transport::Cue(true)), &state);
    assert!(state.position(0).at_cue());

    // The same cached attack is immediately playable on a fresh load.
    graph.apply(Command::Deck(1, Transport::Load(clip, Some(tempo))), &state);
    assert!(state.position(1).at_cue());
    assert_eq!(state.position(1).frame, onset);
    graph.apply(
        Command::Deck(1, Transport::Load(fixture(&[[0; 2]; 128]), None)),
        &state,
    );
    graph.apply(Command::RefreshCue(1), &state);
    assert_eq!(
        (state.position(1).frame, state.position(1).cue),
        (0, Some(0))
    );
}

#[test]
fn main_cue_sets_auditions_latches_and_survives_rewind() {
    let state = Shared::default();
    let mut storage = Default::default();
    let mut g = Graph::new(&mut storage);
    let send = |g: &mut Graph<'_>, action| g.apply(Command::Deck(1, action), &state);
    send(&mut g, Transport::Load(fixture(&[[400, -400]; 2048]), None));
    send(&mut g, Transport::Seek(321));
    send(&mut g, Transport::Cue(true));
    send(&mut g, Transport::Cue(true)); // Duplicate Note On while setting.
    assert_eq!((g.decks[1].cue_point, g.decks[1].playing), (321, false));
    send(&mut g, Transport::Cue(false));
    send(&mut g, Transport::Cue(true));
    let first = render_block(&mut g, &state);
    assert!(g.decks[1].playing && first[0][0] > 0);
    send(&mut g, Transport::Cue(false));
    assert_eq!((g.decks[1].frame, g.decks[1].playing), (321, false));
    send(&mut g, Transport::Cue(true));
    send(&mut g, Transport::TogglePlayback);
    send(&mut g, Transport::Cue(false));
    render_block(&mut g, &state);
    assert!(g.decks[1].playing && g.decks[1].frame > 321);
    send(&mut g, Transport::Cue(true));
    send(&mut g, Transport::Cue(false));
    assert_eq!((g.decks[1].frame, g.decks[1].playing), (321, false));
    send(&mut g, Transport::Cue(true));
    send(&mut g, Transport::Rewind); // Cancel a held audition.
    send(&mut g, Transport::Cue(false));
    assert_eq!(
        (g.decks[1].frame, g.decks[1].playing, g.decks[1].cue_point),
        (0, false, 321)
    );
    send(&mut g, Transport::TogglePlayback);
    send(&mut g, Transport::Cue(true));
    assert_eq!((g.decks[1].frame, g.decks[1].playing), (321, false));
    g.apply(Command::InstantDouble(1), &state);
    assert_eq!(g.decks[0].cue_point, 321);
    send(&mut g, Transport::Load(fixture(&[[1, 1]; 24]), None));
    send(&mut g, Transport::Cue(false));
    assert_eq!(g.decks[1].cue_point, 0);
    assert_eq!(g.decks[0].cue_point, 321);
}

// The PCM fixtures below use a 248-step wheel, about 320 frames per step.
fn jog(gesture: Jog, shifted: bool) -> Transport {
    Transport::Jog(gesture, shifted, 248)
}

#[test]
fn platter_motion_tracks_the_source_resolution_across_packets_and_controller_changes() {
    let state = Shared::default();
    let mut storage = Default::default();
    let mut g = Graph::new(&mut storage);
    let send = |g: &mut Graph<'_>, action| g.apply(Command::Deck(0, action), &state);
    send(
        &mut g,
        Transport::Load(fixture(&vec![[0; 2]; 80_000]), None),
    );
    let target = |g: &Graph<'_>| g.decks[0].platter.destination(g.decks[0].frame);
    for (resolution, quarter) in [(248, 62_i8), (128, 32)] {
        let backward = quarter.saturating_neg();
        // Single steps cover exactly 1.8 seconds. A quarter turn in
        // reverse at 4x search speed returns to the start in one packet.
        for _ in 0..resolution {
            send(&mut g, Transport::Jog(Jog::Top(1), false, resolution));
        }
        assert_eq!(target(&g), 79_380);
        send(
            &mut g,
            Transport::Jog(Jog::Ring(backward), true, resolution),
        );
        assert_eq!(target(&g), 0);

        // One paused rim revolution equals a quarter turn on top.
        for _ in 0..4 {
            send(
                &mut g,
                Transport::Jog(Jog::Ring(quarter), false, resolution),
            );
        }
        assert_eq!(target(&g), 19_845);
        send(
            &mut g,
            Transport::Jog(Jog::Top(backward), false, resolution),
        );
        assert_eq!(target(&g), 0);
    }

    // The first wheel leaves 120/248 of a frame behind. Adding that
    // numerator to the next wheel's 20/128 would move an extra frame.
    send(&mut g, Transport::Jog(Jog::Top(6), false, 248));
    send(&mut g, Transport::Jog(Jog::Top(1), false, 128));
    for _ in 0..3 {
        render_block(&mut g, &state);
    }
    assert_eq!(g.decks[0].frame, 2540);
}

#[test]
fn platter_renders_signed_pcm_across_pages_and_respects_play_pause() {
    let state = Shared::default();
    let mut storage = Default::default();
    let mut g = Graph::new(&mut storage);
    let ramp: Vec<_> = (0..8192_i16).map(|i| [i, -i]).collect();
    let send = |g: &mut Graph<'_>, action| g.apply(Command::Deck(0, action), &state);
    send(&mut g, Transport::Load(fixture(&ramp), None));
    g.apply(Command::Fade(0), &state);
    send(&mut g, Transport::Seek(2208));
    send(&mut g, Transport::TogglePlayback);
    send(&mut g, jog(Jog::Touch(true), false));
    assert_eq!(render_block(&mut g, &state), [[0; 2]; FRAMES]);
    send(&mut g, jog(Jog::Top(-1), false));
    let reverse: Vec<_> = (0..3).flat_map(|_| render_block(&mut g, &state)).collect();
    assert_eq!(reverse[0], [2208 << 8, -2208 << 8]);
    assert!(
        reverse
            .windows(2)
            .all(|w| w[1][0] < w[0][0] && w[1][1] > w[0][1])
    );
    assert_eq!(g.decks[0].frame, 1888);
    assert_eq!(render_block(&mut g, &state), [[0; 2]; FRAMES]);
    send(&mut g, jog(Jog::Touch(false), true));
    assert_eq!(render_block(&mut g, &state)[0], [1888 << 8, -1888 << 8]);
    send(&mut g, Transport::TogglePlayback);
    let paused = g.decks[0].frame;
    send(&mut g, jog(Jog::Ring(1), false));
    assert!(
        render_block(&mut g, &state)
            .windows(2)
            .all(|w| w[1][0] > w[0][0])
    );
    send(&mut g, Transport::Cue(true)); // Catch the last tick before the ramp finishes.
    assert_eq!(g.decks[0].cue_point, paused.saturating_add(80));
    assert!(!g.decks[0].playing);
    send(&mut g, jog(Jog::Top(i8::MIN), true));
    for _ in 0..3 {
        render_block(&mut g, &state);
    }
    assert_eq!(g.decks[0].frame, 0);
    send(&mut g, jog(Jog::Top(i8::MAX), true));
    for _ in 0..3 {
        render_block(&mut g, &state);
    }
    assert_eq!((g.decks[0].frame, g.decks[0].playing), (ramp.len(), false));
}

#[test]
fn rim_bends_at_both_fader_limits_and_releases_on_the_audio_clock() {
    let state = Shared::default();
    let mut storage = Default::default();
    let mut g = Graph::new(&mut storage);
    for locked in [false, true] {
        for (offset, ticks) in [(-Pitch::LIMIT, -8), (Pitch::LIMIT, 8)] {
            let pitch = Pitch::new(offset);
            g.apply(
                Command::Deck(0, Transport::Load(fixture(&[[100, -100]; 20_000]), None)),
                &state,
            );
            g.apply(Command::KeyLock(0, locked), &state);
            g.apply(Command::Pitch(0, pitch), &state);
            g.apply(Command::Deck(0, Transport::TogglePlayback), &state);
            g.apply(Command::Deck(0, jog(Jog::Ring(ticks), false)), &state);
            assert_eq!(g.decks[0].frame, 0);
            render_block(&mut g, &state);
            let base = pitch.source_frames(FRAMES);
            assert!(if ticks > 0 {
                g.decks[0].frame > base
            } else {
                g.decks[0].frame < base
            });
            for _ in 0..64 {
                render_block(&mut g, &state);
            }
            assert_eq!(g.fx[0].pitch, pitch);
            assert_eq!(g.decks[0].pitch, pitch);
            assert_eq!(g.decks[0].key_lock, locked);
            assert_eq!(g.decks[1].frame, 0);
        }
    }
}

#[test]
fn searching_a_progressive_clip_stays_on_published_pcm() {
    let state = Shared::default();
    let mut storage = Default::default();
    let mut g = Graph::new(&mut storage);
    let (mut writer, clip) = Clip::channel();
    writer
        .append(pack(&[[123, -123]; CHUNK_FRAMES]))
        .expect("first PCM page");
    let send = |g: &mut Graph<'_>, action| g.apply(Command::Deck(0, action), &state);
    send(&mut g, Transport::Load(clip, None));
    send(&mut g, Transport::Seek(usize::MAX));
    send(&mut g, Transport::Cue(true));
    send(&mut g, Transport::Cue(false));
    assert_eq!((state.position(0).cue, g.decks[0].frame), (Some(0), 0));
    send(&mut g, Transport::TogglePlayback);
    send(&mut g, jog(Jog::Touch(true), false));
    send(&mut g, jog(Jog::Top(63), true));
    for _ in 0..3 {
        render_block(&mut g, &state);
    }
    assert_eq!(g.decks[0].frame, CHUNK_FRAMES);
    assert_eq!(state.source_gaps[0].take_missing(), 0);
    writer
        .append(pack(&[[456, -456]; 64]))
        .expect("final PCM page");
    drop(writer);
    assert_eq!(render_block(&mut g, &state), [[0; 2]; FRAMES]);
    send(&mut g, jog(Jog::Touch(false), false));
    assert!(render_block(&mut g, &state)[0][0] > 0);
    assert_eq!(g.decks[0].frame, CHUNK_FRAMES + 64);
    assert!(!g.decks[0].playing);
}

#[test]
fn pad_gestures_capture_in_transport_order_and_follow_the_recording()
-> Result<(), Box<dyn core::error::Error>> {
    use crate::hot_cues::CueStore;
    use wavegraph_media::{TrackSource, analysis_files::AnalysisFiles};
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("pads.wav");
    std::fs::write(&path, b"test recording")?;
    let files = AnalysisFiles::adjacent(TrackSource::local(path));
    let (store, _) = CueStore::new()?;
    let first = store.open(files.clone());
    let second = store.open(files.clone());
    store.flush();
    let bank = first
        .get()
        .ok_or("first load is pending")?
        .as_ref()
        .map_err(String::as_str)?;
    assert!(Arc::ptr_eq(
        bank,
        second
            .get()
            .ok_or("second load is pending")?
            .as_ref()
            .map_err(String::as_str)?
    ));
    let state = Shared::default();
    let mut storage = Default::default();
    let mut graph = Graph::new(&mut storage);
    let (mut writer, clip) = Clip::channel();
    writer.append(pack(&[[400, -400]; CHUNK_FRAMES]))?;
    let onset = CHUNK_FRAMES + 50;
    let tempo = Arc::new(DetectedTempo::fixed(
        core::num::NonZeroU16::new(1200).ok_or("test tempo")?,
        Some(onset),
    ));
    graph.apply(
        Command::Deck(0, Transport::Load(clip.clone(), Some(tempo.clone()))),
        &state,
    );
    graph.apply(Command::Deck(1, Transport::Load(clip, Some(tempo))), &state);
    let pad = |slot, clear| Transport::HotCue {
        bank: bank.clone(),
        slot,
        clear,
    };
    // A sets and clears a pad while the first attack is beyond the decoded prefix.
    // B recalls that pad before it is cleared. Only A should auto-seek later.
    graph.apply(Command::Deck(0, pad(0, false)), &state);
    graph.apply(Command::Deck(1, pad(0, false)), &state);
    graph.apply(Command::Deck(0, pad(0, true)), &state);
    writer.append(pack(&[[400, -400]; CHUNK_FRAMES]))?;
    drop(writer);
    for id in 0..2 {
        graph.apply(Command::RefreshCue(id), &state);
        assert_eq!(state.position(id).cue, Some(onset));
    }
    assert_eq!(
        (state.position(0).frame, state.position(0).playing),
        (onset, false)
    );
    assert_eq!(
        (state.position(1).frame, state.position(1).playing),
        (0, true)
    );
    graph.apply(Command::Deck(1, Transport::TogglePlayback), &state);
    graph.apply(Command::Deck(0, Transport::Seek(441)), &state);
    graph.apply(Command::Deck(0, pad(7, false)), &state);
    assert!(!graph.decks[0].playing);
    assert_eq!(bank.frames()[7], Some(441));
    graph.apply(Command::Deck(1, pad(7, false)), &state);
    assert_eq!(
        (
            graph.decks[1].frame,
            graph.decks[1].playing,
            graph.decks[1].cue_point
        ),
        (441, true, onset)
    );
    render_block(&mut graph, &state);
    assert!(graph.decks[1].frame > 441);
    graph.apply(Command::Deck(1, pad(7, false)), &state);
    assert_eq!(graph.decks[1].frame, 441);
    store.flush();
    assert_eq!(files.open_hot_cues()?.1[7], Some(10));
    graph.apply(Command::InstantDouble(1), &state);
    graph.apply(Command::Deck(0, pad(7, true)), &state);
    assert!(graph.decks[0].playing && graph.decks[1].playing);
    graph.apply(Command::Deck(0, Transport::Seek(2 * CHUNK_FRAMES)), &state);
    graph.apply(Command::Deck(0, pad(1, false)), &state); // No playable sample at EOF.
    store.flush();
    assert_eq!(files.open_hot_cues()?.1, [None; 8]);
    Ok(())
}
