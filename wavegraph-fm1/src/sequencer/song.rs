//! FM-1 scene snapshots and persistence for the shared arrangement player.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Bit offsets are bounded by four channels and 32 bars."
)]
use super::{Sequencer, Transport, pattern::Slot};
use crate::panel::{CHANNELS, RackBindings};
use core::ops::{Deref, DerefMut};
use wavegraph_sequencer::song as shared;

pub(crate) use shared::MAX_BARS;
pub(crate) use wavegraph_patterns::bank::{Scene, Song};
pub(crate) type Jam = shared::Jam<Scene>;
pub(crate) type Progress = shared::Progress<Scene>;

pub(super) fn scene(slots: [Slot; CHANNELS], enabled: [bool; CHANNELS]) -> Scene {
    Scene::new(slots.map(Slot::index), enabled).expect("valid FM-1 slots")
}

pub(super) fn slots(scene: Scene) -> [Slot; CHANNELS] {
    scene.slots().map(Slot::at)
}

impl Sequencer {
    fn scene(&self, rack: &RackBindings) -> Scene {
        let tracks = rack.tracks();
        scene(
            tracks.map(|t| self.slot(t.strip, t.instrument.kind)),
            tracks.map(|t| self.enabled[t.strip.index()]),
        )
    }

    fn apply_scene(&mut self, scene: Scene, rack: &RackBindings) {
        for ((t, slot), enabled) in rack
            .tracks()
            .into_iter()
            .zip(slots(scene))
            .zip(scene.enabled())
        {
            if t.strip == self.channel && self.slot(t.strip, t.instrument.kind) != slot {
                self.entry.leave_bar();
            }
            self.selected[t.instrument.kind as usize].set(t.strip, slot);
            self.enabled[t.strip.index()] = enabled;
        }
    }

    pub(crate) fn launch_scene(&mut self, id: u8, rack: &RackBindings) {
        let Some(scene) = self.jam.launch(id, self.transport.generation) else {
            return;
        };
        if !self.transport.playing() {
            self.apply_scene(scene, rack);
        }
    }

    pub(crate) fn store_scene(&mut self, id: u8, rack: &RackBindings) {
        let scene = self.scene(rack);
        if let Some(old) = self.jam.song.scenes.get_mut(usize::from(id))
            && *old != scene
        {
            *old = scene;
            self.save.changed();
        }
    }

    pub(crate) fn record_take(&mut self) {
        if self.jam.locked {
            return;
        }
        if !self.jam.recording && !self.transport.playing() {
            self.transport.toggle();
        }
        self.jam.record(self.transport.generation);
    }

    pub(crate) fn lock_take(&mut self, locked: bool) {
        self.jam.lock(locked);
    }

    pub(crate) fn follow_song(&mut self, progress: Progress, rack: &RackBindings) {
        let feedback = self.jam.follow(progress);
        if let Some(scene) = feedback.scene {
            self.apply_scene(scene, rack);
        }
        if feedback.take_changed {
            self.take_bar = self.take_bar.min(self.jam.song.take.bars.saturating_sub(1));
            self.save.changed();
        }
    }

    pub(crate) fn can_save(&self, progress: Progress) -> bool {
        self.jam.can_save(progress)
    }

    /// During locked replay the audio player owns the pattern mutes. Publish
    /// its mask to the lamps and mixer while preserving any pending panel edits.
    pub(crate) fn snapshot(mut self, progress: Progress) -> Self {
        if self.jam.locked && progress.playing_take {
            self.enabled = progress.scene().enabled();
        }
        self
    }
}

/// Adapts panel channel selections and transport to the shared player.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Player(shared::Player<Scene>);

impl Deref for Player {
    type Target = shared::Player<Scene>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Player {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Player {
    pub(super) fn setup(&mut self, jam: &Jam, transport: Transport, restart: bool) {
        self.0.setup(jam, transport.generation, restart);
    }

    pub(super) fn verify_active(
        &mut self,
        jam: &Jam,
        slots: [Slot; CHANNELS],
        enabled: [bool; CHANNELS],
    ) {
        self.0.verify_active(jam, scene(slots, enabled));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        instrument::Track,
        panel::{Channel, Navigation},
        sequencer::PatternPlayer,
    };
    use wavegraph_dsp::midi::MidiMessage;

    #[test]
    fn saved_scene_addresses_a_track_after_its_instrument_is_replaced() {
        use crate::instrument::Part;
        let mut rack = Navigation::INITIAL.rack;
        let mut seq = Sequencer::INITIAL;
        seq.channel = Channel::Two;
        seq.choose(Part::Bass, Slot::KEYS[3].1);
        seq.store_scene(0, &rack);
        let saved = seq.jam.song.scenes[0];

        assert!(rack.replace(Channel::Two, Part::Tr808));
        seq.choose(Part::Tr808, Slot::FIRST);
        seq.launch_scene(0, &rack);
        assert_eq!(seq.slot(Channel::Two, Part::Tr808), Slot::KEYS[3].1);
        assert_eq!(seq.slot(Channel::Three, Part::Tr808), Slot::FIRST);
        // The second 303's serial was retired. Its panel bank still belongs
        // to track two and the 303 kind when a fresh 303 is installed there.
        assert!(rack.replace(Channel::Two, Part::Bass));
        let track = rack.resolve(RackBindings::TRACKS[1]).expect("second track");
        assert_eq!((track.strip, track.instrument.number()), (Channel::Two, 3));
        assert_eq!(
            seq.slot(track.strip, track.instrument.kind),
            Slot::KEYS[3].1
        );
        assert_eq!(seq.scene(&rack), saved);
    }

    #[test]
    fn replace_queue_at_downbeat_preserves_other_phrases_and_live_keys() {
        let rack = &Navigation::INITIAL.rack;
        let tracks = Track::rack(rack.assignments);
        let mut seq = Sequencer::INITIAL;
        seq.transport.bpm = 120;
        // Two lanes switch. Lane two is muted. Lane four keeps its phrase.
        let desired = scene(
            [Slot::KEYS[5].1, Slot::FIRST, Slot::KEYS[7].1, Slot::FIRST],
            [true, false, true, true],
        );
        seq.jam.song.scenes[2] = desired;
        seq.transport.toggle();
        let mut player = PatternPlayer::new((1000, 1));
        let available = [true, true, false, true]; // live keys own lane three
        let render = |p: &mut PatternPlayer, s: &Sequencer, frames, muted: &mut Option<usize>| {
            p.jam = s.jam;
            p.render(
                frames,
                s.transport,
                &tracks,
                available,
                |_, _| Ok(()),
                |ch, e| {
                    if ch == Channel::Two && e.message == MidiMessage::Control(123, 0) {
                        *muted = Some(e.frame);
                    }
                },
            )
            .expect("unbounded test sink");
        };
        let mut muted = None;
        render(&mut player, &seq, 1, &mut muted);
        seq.launch_scene(1, rack);
        render(&mut player, &seq, 1000, &mut muted);
        seq.launch_scene(2, rack);
        render(&mut player, &seq, 998, &mut muted);
        assert_eq!(seq.jam.pending(player.song_progress()), Some(2));
        assert!(muted.is_none());
        render(&mut player, &seq, 2, &mut muted);
        assert_eq!(muted, Some(1));
        assert_eq!(player.banks().map(|p| p.slot), slots(desired));
        assert_eq!(player.banks().map(|p| p.bar), [0, 1, 0, 1]);
        assert_eq!(player.enabled, [true, false, false, true]);
        seq.follow_song(player.song_progress(), rack);
        assert_eq!(seq.scene(rack), desired);
        assert_eq!(seq.jam.pending(player.song_progress()), None);
    }

    #[test]
    fn record_actual_launches_and_replay_the_opening_rack_on_each_wrap() {
        let rack = &Navigation::INITIAL.rack;
        let mut seq = Sequencer::INITIAL;
        seq.enabled[0] = false;
        seq.store_scene(3, rack);
        seq.enabled[1] = false;
        let opening = seq.scene(rack);
        let mut player = Player::default();
        seq.record_take();
        assert!(!seq.can_save(player.progress));
        player.setup(&seq.jam, seq.transport, true);
        player.downbeat(&seq.jam, || opening);
        player.downbeat(&seq.jam, || opening); // no press for a whole bar
        seq.launch_scene(1, rack);
        seq.launch_scene(3, rack); // replaced before the boundary
        player.setup(&seq.jam, seq.transport, false);
        player.downbeat(&seq.jam, || opening);
        seq.record_take();
        player.setup(&seq.jam, seq.transport, false);
        seq.follow_song(player.progress, rack);
        assert!(seq.can_save(player.progress));
        let take = seq.jam.song.take;
        assert_eq!(take.initial, opening);
        assert_eq!(take.bars, 3);
        assert_eq!(
            (take.launch(0), take.launch(1), take.launch(2)),
            (None, None, Some(3))
        );
        seq.lock_take(true);
        seq.transport.toggle();
        player.setup(&seq.jam, seq.transport, true);
        seq.transport.toggle();
        player.setup(&seq.jam, seq.transport, true);
        for scene in [opening, opening, seq.jam.song.scenes[3], opening] {
            player.downbeat(&seq.jam, || opening);
            assert_eq!(player.progress.scene(), scene);
            assert!(player.progress.playing_take);
            assert_eq!(seq.snapshot(player.progress).enabled, scene.enabled());
        }
        assert_eq!(player.progress.take_bar, 0);
        seq.toggle_track(Channel::One);
        assert_eq!(seq.snapshot(player.progress).enabled, opening.enabled());
        seq.lock_take(false);
        assert_eq!(seq.snapshot(player.progress).enabled, seq.enabled);
    }

    #[test]
    fn replacing_a_take_during_playback_keeps_the_edit_cursor_in_range() {
        let mut seq = Sequencer::INITIAL;
        seq.jam.song.take.bars = 16;
        seq.take_bar = 12;
        seq.transport.toggle();
        let mut player = Player::default();
        seq.record_take();
        player.setup(&seq.jam, seq.transport, false);
        let scene = seq.scene(&Navigation::INITIAL.rack);
        for _ in 0..3 {
            player.downbeat(&seq.jam, || scene);
        }
        seq.record_take();
        player.setup(&seq.jam, seq.transport, false);
        let take = player.progress.take().expect("recorded take");
        seq.follow_song(player.progress, &Navigation::INITIAL.rack);
        assert!(seq.transport.playing());
        assert_eq!(seq.take_bar, 2);
        assert_eq!(seq.jam.song.take, take);
    }

    #[test]
    fn stopping_cancels_pending_launch_and_finishes_or_disarms_take() {
        let rack = &Navigation::INITIAL.rack;
        let mut seq = Sequencer::INITIAL;
        let mut player = Player::default();
        seq.record_take();
        player.setup(&seq.jam, seq.transport, true);
        seq.launch_scene(2, rack);
        seq.transport.toggle();
        player.setup(&seq.jam, seq.transport, true);
        seq.follow_song(player.progress, rack);
        assert_eq!(seq.jam.song.take.bars, 0);
        assert_eq!(seq.jam.pending(player.progress), None);
        assert!(!seq.jam.recording);
        assert!(seq.can_save(player.progress));
        seq.record_take();
        player.setup(&seq.jam, seq.transport, true);
        let panel = seq.scene(rack);
        for _ in 0..=MAX_BARS {
            player.downbeat(&seq.jam, || panel);
        }
        seq.follow_song(player.progress, rack);
        assert_eq!(seq.jam.song.take.bars, MAX_BARS);
        assert!(player.progress.full);
        assert!(!seq.jam.recording);
    }

    #[test]
    fn locked_live_override_wins_then_rejoins_on_the_next_recorded_launch() {
        let mut seq = Sequencer::INITIAL;
        let rack = &Navigation::INITIAL.rack;
        let opening = seq.jam.song.scenes[0];
        seq.jam.song.take = shared::Take::new(opening);
        seq.jam.song.take.bars = 4;
        seq.jam.song.take.set_launch(1, Some(1));
        seq.jam.song.take.set_launch(3, Some(2));
        seq.transport.toggle();
        seq.launch_scene(3, rack); // was queued in FREE
        seq.lock_take(true);
        let mut player = Player::default();
        player.setup(&seq.jam, seq.transport, true);
        player.downbeat(&seq.jam, || opening);
        assert_eq!(player.progress.active, Some(0));
        seq.launch_scene(3, rack);
        player.setup(&seq.jam, seq.transport, false);
        for id in [3, 3, 2, 0] {
            player.downbeat(&seq.jam, || opening);
            assert_eq!(player.progress.active, Some(id));
        }
        assert_eq!(seq.jam.song.take.launch(1), Some(1));
        seq.launch_scene(1, rack);
        seq.lock_take(false);
        player.setup(&seq.jam, seq.transport, false);
        player.downbeat(&seq.jam, || opening);
        assert_eq!(player.progress.active, Some(0));
    }
}
