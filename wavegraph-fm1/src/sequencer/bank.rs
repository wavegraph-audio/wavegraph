//! Atomic SEQ saves contain only the factory fingerprint, song and edited steps.
//! CPU0 unpacks the immutable factory clips into SRAM once before audio starts.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "The edit bank is under 16 KiB and address fields are validated before indexing."
)]
use super::{
    edit::{Address, BANKS, Edits, Step, drum_notes},
    pattern::{Clip, SLOTS},
    song::Song,
};
use crate::{instrument::Part, panel::Channel};
pub(crate) mod transfer;
mod unpack;
use core::sync::atomic::{AtomicU8, AtomicU16, Ordering};
use wavegraph_patterns::{bank as pattern_bank, factory};

#[cfg(target_os = "none")]
const CLIPS: usize = wavegraph_patterns::Bank::ALL.len() * SLOTS;
// One atomic copy spans three flash sectors. The BSP reserves two header pages.
const CAPACITY: usize = 3 * 4096 - 2 * 256;
const EDIT_HEADER: [u8; 8] = {
    let [a, b, c, d] = factory::FINGERPRINT.to_le_bytes();
    [b'W', b'G', b'E', b'1', a, b, c, d]
};
const TAIL: usize = CAPACITY - EDIT_HEADER.len();
const PACKED: &[u8] =
    crate::assets::flash_asset!(u8, include_bytes!(concat!(env!("OUT_DIR"), "/factory.wgp")));

#[cfg(target_os = "none")]
#[unsafe(link_section = ".wavegraph.factory")]
#[used]
static EDIT_SEED: [u8; EDIT_HEADER.len()] = EDIT_HEADER;

const EDIT_BANKS: usize = BANKS.len();
const BARS: usize = crate::panel::CHANNELS * EDIT_BANKS * SLOTS * 4;
const _: () = assert!(EDIT_BANKS == pattern_bank::EDIT_BANK_COUNT);
const _: () = assert!(TAIL < u16::MAX as usize);

fn split(bytes: &[u8]) -> Option<(&[u8], Song)> {
    let tail = bytes.strip_prefix(EDIT_HEADER.as_slice())?;
    if tail.len() > TAIL {
        return None;
    }
    let (song, steps) = pattern_bank::read_song(tail)?;
    index_bars(steps, None)?;
    Some((steps, song))
}

#[cfg(target_os = "none")]
static CLIPS_IN_RAM: core::sync::atomic::AtomicPtr<[Clip; CLIPS]> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

pub(super) fn clip(index: usize) -> Clip {
    #[cfg(target_os = "none")]
    {
        let clips = CLIPS_IN_RAM.load(Ordering::Acquire);
        // All callers run after mount publishes the SRAM directory.
        assert!(!clips.is_null(), "factory directory not mounted");
        // SAFETY: mount initializes the immutable table and its backing bytes once.
        unsafe { (*clips)[index] }
    }
    #[cfg(not(target_os = "none"))]
    Clip::read(factory::IMAGE, index).expect("compiled factory clip")
}

fn address(id: u16) -> Option<Address> {
    let channel = *Channel::ALL.get(usize::from(id >> 12))?;
    let &(part, house_m7) = BANKS.get(usize::from((id >> 8) & 15))?;
    let (slot, bar) = pattern_bank::slot_bar(id.to_le_bytes()[0])?;
    let slot = super::pattern::Slot::at(slot);
    Some(Address {
        house_m7,
        channel,
        part,
        slot,
        bar,
        step: 0,
    })
}

fn bar_index(at: Address) -> usize {
    ((at.channel.index() * EDIT_BANKS + usize::from(at.bank_part())) * SLOTS
        + usize::from(at.slot.number() - 1))
        * 4
        + usize::from(at.bar)
}

// A one-based offset points to the complete record. Zero marks an inherited bar.
#[inline(never)]
fn index_bars(bytes: &[u8], offsets: Option<&[AtomicU16; BARS]>) -> Option<()> {
    if bytes.len() > TAIL {
        return None;
    }
    let mut offset = 1;
    pattern_bank::visit_bars(bytes, |id, record| {
        if let Some(offsets) = offsets {
            let at = address(id).expect("validated bar ID");
            offsets[bar_index(at)].store(
                u16::try_from(offset).expect("bank offset"),
                Ordering::Release,
            );
        }
        offset += record.len();
    })
}

/// Lookup table for the last committed steps. The panel owns unsaved edits.
/// Installation happens with transport stopped and DMA muted. Atomic bytes also
/// keep a display or retiring worker read safe across the publication boundary.
pub(super) struct SavedSteps {
    offsets: [AtomicU16; BARS],
    bytes: [AtomicU8; TAIL],
}
impl SavedSteps {
    pub(super) const fn new() -> Self {
        Self {
            offsets: [const { AtomicU16::new(0) }; BARS],
            bytes: [const { AtomicU8::new(0) }; TAIL],
        }
    }
    pub(super) fn install(&self, bytes: &[u8]) {
        for offset in &self.offsets {
            offset.store(0, Ordering::Release);
        }
        for (to, &byte) in self.bytes.iter().zip(bytes) {
            to.store(byte, Ordering::Relaxed);
        }
        index_bars(bytes, Some(&self.offsets)).expect("validated steps");
    }
    pub(super) fn has_bar(&self, at: Address) -> bool {
        self.offsets[bar_index(at)].load(Ordering::Acquire) != 0
    }
    pub(super) fn step(&self, at: Address) -> Step {
        if at.bar >= 4 || at.step >= 16 {
            return Step::EMPTY;
        }
        let offset = self.offsets[bar_index(at)].load(Ordering::Acquire);
        if offset == 0 {
            return Step::EMPTY;
        }
        let start = usize::from(offset - 1);
        let mut step = Step::EMPTY;
        let read = |i: usize| self.bytes.get(start + i).map(|v| v.load(Ordering::Relaxed));
        if pattern_bank::read_bar_steps(
            read,
            drum_notes(at.part),
            at.step,
            core::slice::from_mut(&mut step),
        )
        .is_some()
        {
            step
        } else {
            Step::EMPTY
        }
    }
}

fn encode(edits: &Edits, song: &Song, buffer: &mut [u8]) -> Option<usize> {
    let (header, tail) = buffer.split_at_mut_checked(EDIT_HEADER.len())?;
    header.copy_from_slice(&EDIT_HEADER);
    let mut used = pattern_bank::write_song(song, tail)?;
    for channel in Channel::ALL {
        // Stable numeric order for the serialized bar identities.
        for (part, house_m7) in BANKS {
            for (_, slot) in super::pattern::Slot::KEYS {
                let bars = slot.factory_clip(part, channel, house_m7).bars;
                // Older organ patches shared edits between voiced and
                // root clips. Preserve later bars even for a short root clip.
                let bars = if part == Part::Wavetable && house_m7 {
                    bars.max(slot.factory_clip(Part::Polysynth, channel, false).bars)
                } else {
                    bars
                };
                for bar in 0..bars {
                    let at = Address {
                        house_m7,
                        channel,
                        part,
                        slot,
                        bar,
                        step: 0,
                    };
                    if !edits.has_bar(at) {
                        continue;
                    }
                    used += pattern_bank::write_bar(
                        at.bar_id(),
                        drum_notes(part),
                        |step| edits.committed_step(Address { step, ..at }),
                        &mut tail[used..],
                    )?;
                }
            }
        }
    }
    (used <= TAIL).then_some(header.len() + used)
}

#[cfg(target_os = "none")]
pub(crate) mod flash {
    use super::*;
    use crate::sequencer::{
        edit::{EDITS, SAVED},
        save::SaveStatus,
    };
    use fm1_rticx::bsp::storage::{Error, StoragePort};
    use static_cell::{ConstStaticCell, StaticCell};
    use transfer::{Import, Transfer};
    use wavegraph_remote::bank::{self, Failure, Record};

    fn retry_busy<T>(mut attempt: impl FnMut() -> Result<T, Error>) -> Result<T, Error> {
        match attempt() {
            Err(Error::Busy) => attempt(),
            result => result,
        }
    }

    pub struct Writer {
        mounted: bool,
        work: &'static mut [u8; CAPACITY],
        transfer: Transfer,
        saved_song: Song,
        steps_len: usize,
    }

    // Release the directory and edit-bank construction frame before CPU0
    // decodes the audio graph on the same stack.
    #[inline(never)]
    pub(crate) fn mount(port: &mut StoragePort) -> (Writer, Song) {
        static WORK: ConstStaticCell<[u8; CAPACITY]> = ConstStaticCell::new([0; CAPACITY]);
        static FACTORY: ConstStaticCell<[u8; factory::LEN]> =
            ConstStaticCell::new([0; factory::LEN]);
        static DIRECTORY: StaticCell<[Clip; CLIPS]> = StaticCell::new();

        // The BSP clears both byte buffers on every boot. The directory holds
        // references into the decoded image, so publish it only after decoding.
        let work = WORK.take();
        let image = FACTORY.take();
        unpack::decode(PACKED, image).expect("compiled factory bank");
        let directory = DIRECTORY.init_with(|| {
            core::array::from_fn(|i| Clip::read(image, i).expect("compiled factory clip"))
        });
        CLIPS_IN_RAM.store(directory, Ordering::Release);
        SAVED.install(&[]);
        let song = (|| {
            // SAFETY: the app links fm1-storage.x, both CPU1 loops checkpoint, and
            // CPU0 owns SPI0. The audio, display and USB DMA buffers are in SRAM.
            let len = retry_busy(|| {
                let mut store = unsafe { port.open(*b"WGSE") }?;
                if store.slot_count() != 1 || store.max_len() != CAPACITY {
                    return Err(Error::OutOfRange);
                }
                store.load(0, work)
            })
            .ok()??;
            let (steps, song) = split(&work[..len])?;
            SAVED.install(steps);
            let steps_len = steps.len();
            Some((song, steps_len))
        })();
        let mounted = song.is_some();
        super::super::edit::init_live();
        let (song, steps_len) = song.unwrap_or((Song::INITIAL, 0));
        (
            Writer {
                mounted,
                work,
                transfer: Transfer::Idle,
                saved_song: song,
                steps_len,
            },
            song,
        )
    }

    impl Writer {
        pub(crate) fn disconnect(&mut self) {
            self.transfer = Transfer::Idle;
        }

        #[inline(never)]
        pub(crate) fn reply(
            &mut self,
            id: u32,
            record: Record<'_>,
            import: &mut Import,
            out: &mut [u8],
        ) -> usize {
            let tail = &mut self.work[EDIT_HEADER.len()..];
            let reply = if !self.mounted {
                Record::Error(Failure::Storage)
            } else if record == Record::Open && !import.busy() {
                let song_len =
                    pattern_bank::write_song(&self.saved_song, tail).expect("mounted song fits");
                let end = song_len + self.steps_len;
                for (to, from) in tail[song_len..end].iter_mut().zip(&SAVED.bytes) {
                    *to = from.load(Ordering::Relaxed);
                }
                self.transfer.open(id, factory::FINGERPRINT, &tail[..end])
            } else {
                self.transfer.handle(id, record, tail, import)
            };
            bank::encode(id, reply, out).unwrap_or(0)
        }

        pub(crate) fn available(&self) -> bool {
            self.mounted
        }

        pub(crate) fn save(&mut self, port: &mut StoragePort, song: &Song) -> SaveStatus {
            self.disconnect();
            if !self.mounted {
                return SaveStatus::Unavailable;
            }
            let Some(len) = encode(&EDITS, song, self.work) else {
                return SaveStatus::Full;
            };
            self.persist(port, len)
        }

        pub(crate) fn import(&mut self, port: &mut StoragePort, id: u32) -> (SaveStatus, Song) {
            let Transfer::Ready { id: staged, len } = core::mem::take(&mut self.transfer) else {
                return (SaveStatus::Failed, self.saved_song);
            };
            if id != staged {
                return (SaveStatus::Failed, self.saved_song);
            }
            self.work[..EDIT_HEADER.len()].copy_from_slice(&EDIT_HEADER);
            let status = self.persist(port, EDIT_HEADER.len() + usize::from(len));
            (status, self.saved_song)
        }

        fn persist(&mut self, port: &mut StoragePort, len: usize) -> SaveStatus {
            // SAFETY: same system-wide ownership as mount. Audio has published
            // two silent DMA halves and stopped submitting worker jobs.
            // UART1 keeps receiving into its permanent SRAM ring.
            let result = retry_busy(|| {
                let mut store = unsafe { port.open(*b"WGSE") }?;
                let bytes = &self.work[..len];
                match store.save(0, bytes) {
                    // Power loss can tear the ownership tag of the inactive copy.
                    // Mount already validated a complete bank in this exclusive
                    // partition. Reclaim preserves that bank while clearing its peer.
                    Err(Error::Occupied) => {
                        store.reclaim(0)?;
                        store.save(0, bytes)
                    }
                    result => result,
                }
            });
            if result.is_err() {
                return SaveStatus::Failed;
            }
            let (song, steps) = pattern_bank::read_song(&self.work[EDIT_HEADER.len()..len])
                .expect("validated song");
            SAVED.install(steps);
            EDITS.saved();
            self.steps_len = steps.len();
            self.saved_song = song;
            SaveStatus::Saved
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::GuitarMode;
    use crate::sequencer::generate::{Options, Roll};
    use wavegraph_dsp::midi::Note;

    #[test]
    fn packed_factory_reconstructs_every_clip_and_the_sync_fingerprint() {
        let mut image = [0; factory::LEN];
        assert_eq!(unpack::decode(PACKED, &mut image), Some(()));
        assert_eq!(&image, factory::IMAGE);
        assert_eq!(
            wavegraph_remote::bank::fingerprint(&image),
            factory::FINGERPRINT
        );
        assert!(unpack::decode(&PACKED[..PACKED.len() - 1], &mut image).is_none());
    }

    // flash-layout.mjs verifies the installer against this exact .bin file.
    // Check the bank with the same decoder that runs at boot.
    #[test]
    #[ignore = "requires the packaged firmware and readelf"]
    fn packaged_factory_bank() {
        use std::{env, fs, path::PathBuf, process::Command};

        let path = PathBuf::from(env::var_os("WAVEGRAPH_IMAGE").expect("firmware path"));
        let raw = fs::read(path.with_extension("bin")).expect("packaged firmware");
        let elf = Command::new("readelf")
            .arg("-SW")
            .arg(path.with_extension("elf"))
            .output()
            .expect("readelf");
        assert!(elf.status.success());
        let sections = String::from_utf8(elf.stdout).expect("section table");
        let mut fields = sections
            .split_once(".fm1_assets ")
            .expect("asset section")
            .1
            .split_whitespace();
        assert_eq!(fields.next(), Some("PROGBITS"));
        let mut hex = || usize::from_str_radix(fields.next().expect("field"), 16).expect("hex");
        let start = hex() - 0x0200_0120;
        let _file_offset = hex();
        let upper = &raw[start..start + hex()];
        let offset = upper
            .windows(4)
            .position(|w| w == b"WGP1")
            .expect("factory patterns in assets.bin");
        let packed = &upper[offset..offset + PACKED.len()];
        assert_eq!(packed, PACKED);
        assert_eq!(
            raw.windows(packed.len()).filter(|w| *w == packed).count(),
            1
        );
        assert!(!raw.windows(factory::LEN).any(|w| w == factory::IMAGE));
        let mut image = [0; factory::LEN];
        unpack::decode(packed, &mut image).expect("installed bank");
        assert_eq!(&image, factory::IMAGE);
        assert_eq!(u16::from_le_bytes([image[6], image[7]]), 6 + 160 * 2);
        // The emulator image now spans the optional samples above SEQ.
        // Its first byte maps to physical 0x04120. Copy A starts at
        // 0xD6000, one header page before the WGE1 tag and fingerprint.
        let seed = &raw[0xd6000 - 0x4120 + 256..];
        assert_eq!(&seed[..4], b"WGE1");
        assert_eq!(
            &seed[4..8],
            &wavegraph_remote::bank::fingerprint(&image).to_le_bytes()
        );
    }

    fn commit(pool: &Edits, saved: &SavedSteps, bytes: &mut [u8]) -> usize {
        let len = encode(pool, &Song::INITIAL, bytes).expect("fits the bank");
        let (tail, song) = split(&bytes[..len]).expect("valid complete record");
        assert_eq!(song, Song::INITIAL);
        saved.install(tail);
        pool.saved();
        len
    }

    #[test]
    fn transposed_phrase_reloads_as_independent_steps() {
        use crate::sequencer::Sequencer;

        let edits = Edits::new();
        let mut seq = Sequencer::INITIAL;
        seq.toggle_page();
        seq.step_edit();
        seq.turn_entry(&edits, Part::Bass, [1, 0, 0], false, &Song::INITIAL);
        assert!(seq.entry.active());
        let start = seq.edit_address(Part::Bass, false, None).expect("303 STEP");
        seq.write_phrase(&edits, start, 49, &Song::INITIAL);
        seq.write_phrase(&edits, Address { step: 4, ..start }, 53, &Song::INITIAL);
        let saved = Box::leak(Box::new(SavedSteps::new()));
        commit(&edits, saved, &mut [0; CAPACITY]);
        let mounted = Edits::with_saved(saved);
        for step in 0..4 {
            let left = mounted.step(Address { step, ..start });
            let right = mounted.step(Address {
                step: 4 + step,
                ..start
            });
            assert!(left.edited() && right.edited());
            assert_eq!(left.tied(), right.tied());
            assert_eq!(left.slide(), right.slide());
            assert!(
                left.notes()
                    .map(|mut n| {
                        n.number += 4;
                        n
                    })
                    .eq(right.notes())
            );
        }
        assert!(!mounted.step(Address { step: 8, ..start }).edited());
        assert!(!mounted.has_changes());
    }

    #[test]
    fn recorded_trill_keeps_both_slides_after_save_and_reload() {
        use crate::sequencer::{
            Assignment, Message, Navigation, PatternPlayer, Sequencer, Track, edit::Recorder,
        };
        // A single-string 9PM trill still transfers its gate on NYLON.
        for (id, nylon) in [(0x0210, false), (0x0c10, false), (0x0c10, true)] {
            let start = address(id).expect("first 303 or guitar slot");
            let low = Note {
                number: 60,
                velocity: 96,
            };
            let high = Note {
                number: 67,
                velocity: 112,
            };
            let edits = Edits::new();
            let mut rec = Recorder::default();
            rec.advance(&edits, Some(start));
            assert!(rec.strike(&edits, 60, low));
            rec.advance(&edits, Some(Address { step: 1, ..start }));
            assert!(rec.strike(&edits, 67, high));
            rec.release(67);
            rec.advance(&edits, Some(Address { step: 2, ..start }));
            rec.release(60);

            let saved = Box::leak(Box::new(SavedSteps::new()));
            commit(&edits, saved, &mut [0; CAPACITY]);
            let mut player = PatternPlayer::new((3200, 1));
            player.edits = Box::leak(Box::new(Edits::with_saved(saved)));
            let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
            tracks[0] = Track::new(Assignment::new(start.part));
            if nylon {
                tracks[0].turn_algorithm(crate::panel::View::Scope, None, 1);
                assert_eq!(tracks[0].guitar_mode(), GuitarMode::Poly);
            }
            let mut seq = Sequencer::INITIAL;
            seq.transport.bpm = 150;
            seq.record();
            let mut notes = Vec::new();
            // At 150 BPM each sixteenth takes 320 frames. The last key
            // closes three quarters of the way through the third step.
            player
                .render(
                    960,
                    seq.transport,
                    &tracks,
                    [true, false, false, false],
                    |channel, event| {
                        if channel == Channel::One
                            && matches!(
                                event.message,
                                Message::Guitar(_)
                                    | Message::Bass(
                                        wavegraph_303::Message::NoteOn { .. }
                                            | wavegraph_303::Message::NoteOff(_)
                                    )
                            )
                        {
                            notes.push((event.frame, event.message));
                        }
                        Ok(())
                    },
                    |_, _| {},
                )
                .expect("host event sinks");
            assert_eq!(
                notes,
                [
                    (0, start.part.note_on(low, false)),
                    (320, start.part.note_on(high, true)),
                    (640, start.part.note_on(low, true)),
                    (880, start.part.note_off(60)),
                ]
            );
        }
    }

    #[test]
    fn guitar_chord_releases_and_mode_changes_survive_a_cold_mount() {
        use crate::sequencer::{
            Assignment, Message, Navigation, PatternPlayer, Sequencer, Track, edit::Recorder,
        };
        use wavegraph_dsp::midi::MidiMessage::{Off, On};
        use wavegraph_guitar::Message as Guitar;

        let start = address(0x0c10).expect("first Guitar slot");
        let at = |step| Some(Address { step, ..start });
        let note = |number| Note {
            number,
            velocity: 90,
        };
        let pool = Edits::new();
        let mut rec = Recorder::default();
        rec.set_guitar_mode(GuitarMode::Poly);
        rec.advance(&pool, at(0));
        for key in [60, 64, 67, 71] {
            assert!(rec.strike(&pool, key, note(key)));
        }
        assert!(!rec.strike(&pool, 72, note(72)));

        // Lift E and add F. Only those two voices should change at step 1.
        rec.release(64);
        assert_eq!(rec.advance(&pool, at(1)), Some(true));
        assert!(rec.strike(&pool, 65, note(65)));
        for step in [2, 3] {
            assert_eq!(rec.advance(&pool, at(step)), Some(true));
        }
        let saved = Box::leak(Box::new(SavedSteps::new()));
        commit(&pool, saved, &mut [0; CAPACITY]);
        let mut player = PatternPlayer::new((3200, 1));
        player.edits = Box::leak(Box::new(Edits::with_saved(saved)));
        let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        tracks[0] = Track::new(Assignment::new(Part::Guitar));
        let mut seq = Sequencer::INITIAL;
        seq.transport.bpm = 150;
        seq.record();

        // Each sixteenth lasts 320 frames. Change from NYLON to HOOKY
        // halfway through a held chord, then turn back to NYLON. HOOKY
        // must play the saved C4 without applying its panel octave shift.
        let mut graph = Vec::new();
        let mut wire = Vec::new();
        for (frame, frames, turn) in [(0, 480, 1), (480, 480, 1), (960, 320, -1)] {
            tracks[0].turn_algorithm(crate::panel::View::Scope, None, turn);
            player
                .render(
                    frames,
                    seq.transport,
                    &tracks,
                    [true, false, false, false],
                    |_, event| {
                        if let Message::Guitar(message) = event.message {
                            graph.push((frame + event.frame, message));
                        }
                        Ok(())
                    },
                    |_, event| {
                        if matches!(event.message, On(_) | Off(_)) {
                            wire.push((frame + event.frame, event.message));
                        }
                    },
                )
                .expect("host event sinks");
        }

        // Each mode switch closes the old bank's gates. Slide reads just
        // C, while the next Poly step still has all four saved pitches.
        let mut expected = Vec::new();
        for (frame, released, picked) in [
            (0, &[][..], &[60, 64, 67, 71][..]),
            (320, &[64], &[65]),
            (480, &[60, 65, 67, 71], &[]),
            (640, &[], &[60]),
            (960, &[60], &[60, 67, 71, 65]),
            (1200, &[60, 67, 71, 65], &[]),
        ] {
            expected.extend(released.iter().map(|&key| (frame, Off(key))));
            expected.extend(picked.iter().map(|&key| (frame, On(note(key)))));
        }
        assert_eq!(wire, expected);
        let picks: Vec<_> = expected
            .iter()
            .map(|&(frame, msg)| {
                (
                    frame,
                    match msg {
                        On(n) => Guitar::note_on(n, false),
                        Off(n) => Guitar::NoteOff(n),
                        _ => unreachable!(),
                    },
                )
            })
            .collect();
        assert_eq!(graph, picks);
    }

    #[test]
    fn recorded_holds_chord_releases_and_303_overlaps_survive_a_cold_mount() {
        use crate::sequencer::{
            Assignment, Message, Navigation, PatternPlayer, Sequencer, Track, edit::Recorder,
        };
        use wavegraph_303::Message as Bass;
        use wavegraph_dsp::midi::MidiMessage::{Off, On};

        let pool = Edits::new();
        let mut rec = Recorder::default();
        let bass = address(0x0210).expect("303 on strip one");
        let chord = address(0x1b10).expect("polysynth on strip two");
        let note = |number| Note {
            number,
            velocity: 91,
        };
        rec.advance(&pool, Some(bass));
        assert!(rec.strike(&pool, 53, note(41)));
        for step in [1, 2] {
            assert_eq!(
                rec.advance(&pool, Some(Address { step, ..bass })),
                Some(true)
            );
        }
        assert!(rec.strike(&pool, 60, note(48)));
        rec.release(53);
        rec.release(60);
        assert_eq!(rec.advance(&pool, Some(Address { step: 3, ..bass })), None);
        assert!(rec.strike(&pool, 58, note(46)));
        rec.release(58);

        rec.advance(&pool, Some(chord));
        for key in [60, 64, 67, 71] {
            assert!(rec.strike(&pool, key, note(key)));
        }
        rec.release(64);
        assert_eq!(
            rec.advance(&pool, Some(Address { step: 1, ..chord })),
            Some(true)
        );
        rec.advance(&pool, None);
        let mut seq = Sequencer::INITIAL;
        seq.write_note(
            &pool,
            chord,
            note(71),
            true,
            GuitarMode::Slide,
            &Song::INITIAL,
        );
        seq.write_note(
            &pool,
            Address { step: 1, ..chord },
            note(71),
            true,
            GuitarMode::Slide,
            &Song::INITIAL,
        );

        let saved = Box::leak(Box::new(SavedSteps::new()));
        commit(&pool, saved, &mut [0; CAPACITY]);
        let mut player = PatternPlayer::new((3200, 1));
        player.edits = Box::leak(Box::new(Edits::with_saved(saved)));
        let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        tracks[1] = Track::new(Assignment::new(Part::Polysynth));
        seq.transport.bpm = 150; // 320 frames per sixteenth
        seq.record();
        let mut midi = Vec::new();
        let mut graph = Vec::new();
        for (start, frames) in [(0, 320), (320, 590), (910, 300)] {
            player
                .render(
                    frames,
                    seq.transport,
                    &tracks,
                    [true, true, false, false],
                    |c, e| {
                        if c == Channel::One {
                            graph.push((start + e.frame, e.message));
                        }
                        Ok(())
                    },
                    |c, e| {
                        if matches!(e.message, On(_) | Off(_)) {
                            midi.push((c, start + e.frame, e.message));
                        }
                    },
                )
                .expect("host event sinks");
        }
        let lane = |channel, end| {
            midi.iter()
                .filter_map(|&(c, frame, msg)| {
                    (c == channel && frame < end).then_some((frame, msg))
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            lane(Channel::One, 1210),
            [
                (0, On(note(41))),
                (640, On(note(48))),
                (640, Off(41)),
                (880, Off(48)),
                (960, On(note(46))),
                (1200, Off(46)),
            ]
        );
        assert_eq!(
            lane(Channel::Two, 640),
            [
                (0, On(note(60))),
                (0, On(note(64))),
                (0, On(note(67))),
                (320, Off(64)),
                (560, Off(60)),
                (560, Off(67)),
            ]
        );
        assert!(graph.iter().any(|&(f, m)| f == 640
            && matches!(
                m,
                Message::Bass(Bass::NoteOn {
                    note: 48,
                    slide: true,
                    ..
                })
            )));
        assert!(
            !graph
                .iter()
                .any(|&(_, m)| m == Message::Bass(Bass::NoteOff(41)))
        );
    }

    #[test]
    fn restoring_a_saved_snare_replays_the_exact_source_midi() {
        use crate::sequencer::{Lane, Navigation, PatternSource, Route, Track};
        use wavegraph_dsp::midi::MidiMessage;

        // A one-bar WGS1 clip. The alternate snare rings into the next step.
        // CC20 comes immediately before the second closed hat on the same tick.
        let clip = Clip::read(
            &[
                b'W', b'G', b'S', b'1', 42, 0, 8, 0, 1, 2, 7, 0, 42, 40, 0x19, 0, 40, 99, 0x29, 0,
                42, 61, 0x38, 0, 42, 0, 0x5b, 0, 20, 76, 0x59, 0, 42, 111, 0x78, 0, 42, 0, 0x98, 0,
                40, 0,
            ],
            0,
        )
        .expect("valid test performance");
        let original: Vec<_> = clip
            .events
            .iter()
            .map(|e| (usize::from(e.tick()), e.message()))
            .collect();
        let saved = Box::leak(Box::new(SavedSteps::new()));
        let edits = Edits::with_saved(saved);
        let at = address(0x3310).expect("first 909 bar on channel four");
        let pad = Note {
            number: 38,
            velocity: 99,
        };
        let track = &Track::rack(Navigation::INITIAL.rack.assignments)[at.channel.index()];
        let play = || {
            let mut lane = Lane::EMPTY;
            let mut midi = Vec::new();
            let source = PatternSource {
                clip: &clip,
                edits: Some((&edits, at, GuitarMode::Slide)),
            };
            for tick in 0..16 {
                lane.advance(
                    &source,
                    true,
                    &mut Route {
                        frame: tick,
                        channel: at.channel,
                        track,
                        graph: &mut |_, _| Ok(()),
                        wire: &mut |_, e| midi.push((e.frame, e.message)),
                    },
                )
                .expect("drum playback");
            }
            midi
        };
        assert_eq!(play(), original);
        let without_snare: Vec<_> = original
            .iter()
            .copied()
            .filter(|(_, m)| {
                !matches!(
                    m,
                    MidiMessage::On(Note { number: 40, .. }) | MidiMessage::Off(40)
                )
            })
            .collect();
        assert!(edits.write(at, pad, true));
        assert_eq!(play(), without_snare);
        let mut image = vec![0; CAPACITY];
        commit(&edits, saved, &mut image);
        assert_eq!(play(), without_snare);
        assert!(edits.write(at, pad, true));
        assert!(edits.has_changes());
        assert_eq!(play(), original);
        let len = commit(&edits, saved, &mut image);
        assert!(split(&image[..len]).expect("cold mount").0.is_empty());
        assert_eq!(play(), original);
    }

    #[test]
    fn drum_dynamics_keep_short_and_manual_gates_through_a_cold_mount() {
        use crate::sequencer::{Sequencer, edit::events};
        use wavegraph_dsp::midi::{MidiMessage, Note};
        let saved = Box::leak(Box::new(SavedSteps::new()));
        let edits = Edits::with_saved(saved);
        let mut seq = Sequencer::INITIAL;
        seq.channel = Channel::Four;
        seq.step_edit();
        let part = Part::Tr909;
        let at = seq.edit_address(part, false, None).expect("drum editor");
        assert!(edits.write(
            at,
            Note {
                number: 44,
                velocity: 63
            },
            false
        ));
        seq.drum_velocity(&edits, part, 0, -127, &Song::INITIAL);
        let mut bytes = [0; CAPACITY];
        commit(&edits, saved, &mut bytes);
        let step = saved.step(at);
        assert_eq!(events(&step, 2).collect::<Vec<_>>(), [MidiMessage::Off(36)]);
        assert_eq!(events(&step, 6).collect::<Vec<_>>(), [MidiMessage::Off(44)]);
        assert_eq!(seq.drum_level(&edits, part), Some(1));
        seq.end_drum_gesture();
        seq.drum_velocity(&edits, part, 0, 29, &Song::INITIAL);
        seq.undo_drum(&edits, part, &Song::INITIAL);
        assert_eq!(edits.step(at), step);
        assert!(!edits.has_changes());
    }

    #[test]
    fn drum_rows_toggle_factory_and_saved_hits_without_changing_other_voices() {
        use crate::sequencer::Sequencer;
        use wavegraph_909::Voice;

        let saved = Box::leak(Box::new(SavedSteps::new()));
        let edits = Edits::with_saved(saved);
        let mut seq = Sequencer::INITIAL;
        seq.step_edit();
        let mut bytes = [0; CAPACITY];
        for (part, channel) in [(Part::Tr808, Channel::Three), (Part::Tr909, Channel::Four)] {
            seq.channel = channel;
            seq.drum_voice = Voice::ClosedHat;
            seq.cursor = 0;
            let at = seq.edit_address(part, false, None).expect("step editor");
            let clip = at.slot.clip(part, channel);
            let voices = || Voice::ALL.map(|v| edits.has_hit(&clip, at, Some(v)));
            let initial = Voice::ALL.map(|voice| {
                clip.events
                    .iter()
                    .take_while(|e| e.tick() < wavegraph_sequencer::TICKS_PER_STEP)
                    .any(|e| match e.message() {
                        wavegraph_dsp::midi::MidiMessage::On(n) => {
                            part.drum(n.number) == Some(voice)
                        }
                        _ => false,
                    })
            });
            assert_eq!(voices(), initial);
            seq.toggle_drum_step(&edits, part, 0, 103, true, &Song::INITIAL);
            assert_eq!(seq.save, crate::sequencer::save::SaveStatus::Changed);
            seq.toggle_drum_step(&edits, part, 0, 103, true, &Song::INITIAL);
            assert_eq!(seq.save, crate::sequencer::save::SaveStatus::Clean);
            assert_eq!(voices(), initial);
            seq.toggle_drum_step(&edits, part, 0, 103, false, &Song::INITIAL);
            let mut expected = initial;
            expected[Voice::ClosedHat as usize] ^= true;
            assert_eq!(voices(), expected);

            // A saved 909 hit can use its alternate MIDI pitch. The same cell
            // also owns an independent snare edit that must survive both toggles.
            let pitch = if part == Part::Tr909 { 44 } else { 42 };
            assert!(edits.write(
                at,
                Note {
                    number: pitch,
                    velocity: 96
                },
                false
            ));
            let snare = Note {
                number: 38,
                velocity: 72,
            };
            let revision = seq.edit_revision;
            seq.write_note(&edits, at, snare, false, GuitarMode::Slide, &Song::INITIAL);
            assert!(!seq.full);
            assert_ne!(seq.edit_revision, revision);
            commit(&edits, saved, &mut bytes);
            assert!(edits.has_hit(&clip, at, Some(Voice::ClosedHat)));
            assert!(
                seq.toggle_drum_step(&edits, part, 0, 101, false, &Song::INITIAL)
                    .is_none()
            );
            commit(&edits, saved, &mut bytes);
            assert!(!edits.has_hit(&clip, at, Some(Voice::ClosedHat)));
            let note = seq.toggle_drum_step(&edits, part, 0, 101, false, &Song::INITIAL);
            assert_eq!(
                note,
                Some(Note {
                    number: 42,
                    velocity: 101
                })
            );
            assert!(edits.step(at).notes().any(|n| n == snare));
            assert!(edits.restore(at));
            assert!(!edits.has_hit(&clip, at, Some(Voice::ClosedHat)));
            seq.toggle_drum_step(&edits, part, 0, 101, true, &Song::INITIAL);
            assert_eq!(
                edits.step(at).drum_edit(Voice::ClosedHat as usize),
                wavegraph_sequencer::drum::DrumEdit::Inherit
            );
            assert_eq!(
                edits.has_hit(&clip, at, Some(Voice::ClosedHat)),
                initial[Voice::ClosedHat as usize]
            );
            assert!(edits.step(at).notes().any(|n| n == snare));
            commit(&edits, saved, &mut bytes);
        }
    }

    #[test]
    fn duplicate_keeps_chord_velocities_and_skips_saved_bars_on_reuse() {
        use crate::sequencer::{Sequencer, edit::BankAction};

        let mut seq = Sequencer::INITIAL;
        seq.toggle_page();
        let saved = Box::leak(Box::new(SavedSteps::new()));
        let pool = Edits::with_saved(saved);
        let chord = address(0x0110).expect("organ on channel one");
        let mut image = [0; CAPACITY];
        let notes = [60, 63, 67, 70].map(|number| Note {
            number,
            velocity: number,
        });
        for note in notes {
            assert!(pool.write(chord, note, false));
        }
        commit(&pool, saved, &mut image);
        let duplicate = |seq: &mut Sequencer| {
            seq.bank_action(
                BankAction::Duplicate,
                &pool,
                Part::Wavetable,
                true,
                None,
                &Song::INITIAL,
            );
            seq.variation.expect("made a copy").0
        };
        let first = duplicate(&mut seq);
        assert_eq!(first.slot.number(), 16);
        commit(&pool, saved, &mut image);
        let mut fresh = Sequencer::INITIAL;
        fresh.toggle_page();
        assert_eq!(duplicate(&mut fresh).slot.number(), 15);
        for at in [first, chord] {
            assert_eq!(pool.step(at).notes().collect::<Vec<_>>(), notes);
        }
    }

    #[test]
    fn saved_bar_ids_stay_independent_of_instrument_picker_order() {
        // Slot 1 on channel 1. House Organ inherits the old organ ID.
        for (id, part, house_m7) in [
            (0x0010, Part::Mono, false),
            (0x0110, Part::Wavetable, true),
            (0x0210, Part::Bass, false),
            (0x0310, Part::Tr909, false),
            (0x0410, Part::Tr808, false),
            (0x0510, Part::Supersaw, false),
            (0x0610, Part::Wavetable, false),
            (0x0710, Part::Fm, false),
            (0x0810, Part::Sampler, false),
            (0x0910, Part::Hoover, false),
            (0x0a10, Part::Sampler, true),
            (0x0b10, Part::Polysynth, false),
            (0x0c10, Part::Guitar, false),
        ] {
            let at = address(id).expect("valid bank ID");
            assert_eq!((at.part, at.house_m7), (part, house_m7));
            assert_eq!(at.bar_id(), id);
        }
    }

    #[test]
    fn cold_mounts_and_resaves_a_desktop_cowbell_edit() {
        let tail = [
            0x10, 0x02, 3, 0, 0xc1, 0xad, 100, 0xc1, 47, 0xe4, 0x10, 0x0a, 2, 0, 0x81, 60, 77,
            0x10, 0x24, 1, 0, 0xa0, 0x20, 56, 113,
        ];
        let image = [EDIT_HEADER.as_slice(), &tail].concat();
        assert!(split(&image[..image.len() - 1]).is_none());
        let (bars, song) = split(&image).expect("complete desktop edit");
        let saved = Box::leak(Box::new(SavedSteps::new()));
        saved.install(bars);
        let bass = address(0x0210).expect("first 303");
        assert!(saved.step(bass).tied());
        assert_eq!(saved.step(Address { step: 1, ..bass }).slide(), Some(true));
        let sampler = address(0x0a10).expect("alternate sampler");
        assert_eq!((sampler.part, sampler.house_m7), (Part::Sampler, true));
        let chord = saved.step(Address { step: 1, ..sampler });
        assert_eq!(
            chord.notes().collect::<Vec<_>>(),
            [Note {
                number: 60,
                velocity: 77
            }]
        );
        let hit = saved.step(address(0x2410).expect("808"));
        assert_eq!(hit.mask, 0xa0);
        assert_eq!(
            hit.notes().collect::<Vec<_>>(),
            [Note {
                number: 56,
                velocity: 113
            }]
        );
        let mut buffer = vec![0; image.len()];
        assert_eq!(
            encode(&Edits::with_saved(saved), &song, &mut buffer),
            Some(image.len())
        );
        assert_eq!(buffer, image);
    }

    #[test]
    fn scenes_share_the_bank_with_legacy_edits_and_validate_before_mount() {
        let saved = Box::leak(Box::new(SavedSteps::new()));
        let pool = Edits::with_saved(saved);
        let at = Address {
            house_m7: false,
            channel: Channel::Four,
            part: Part::Polysynth,
            slot: super::super::pattern::Slot::FIRST,
            bar: 0,
            step: 15,
        };
        let note = Note {
            number: 61,
            velocity: 110,
        };
        assert!(pool.write(at, note, false));
        let mut buffer = vec![0; CAPACITY];
        let legacy = commit(&pool, saved, &mut buffer);
        let old_edits = buffer[EDIT_HEADER.len()..legacy].to_vec();

        let mut song = Song::INITIAL;
        song.scenes[3] = song.scenes[1];
        song.take.initial = song.scenes[2];
        song.take.bars = 5;
        song.take.set_launch(4, Some(3));
        let length = encode(&pool, &song, &mut buffer).expect("room for song and edits");
        let (steps, restored) = split(&buffer[..length]).expect("cold mount");
        assert_eq!(restored, song);
        assert_eq!(steps, &old_edits);
        saved.install(steps);
        assert_eq!(saved.step(at).notes().collect::<Vec<_>>(), [note]);
        assert!(encode(&pool, &song, &mut buffer[..length - 1]).is_none());
        assert_eq!(saved.step(at).notes().count(), 1);

        let tail = EDIT_HEADER.len();
        let prefix_length = 6;
        assert!(split(&buffer[..tail + prefix_length]).is_none());
        buffer[tail + 3] = b'3';
        assert!(split(&buffer[..length]).is_none());
        buffer[tail + 3] = b'1';
        buffer[tail + 4..tail + prefix_length].fill(0xff);
        assert!(split(&buffer[..length]).is_none());
    }

    #[test]
    fn replace_every_instrument_slot_across_saves_and_cold_mount() {
        let saved = Box::leak(Box::new(SavedSteps::new()));
        let pool = Edits::with_saved(saved);
        let mut bytes = vec![0; CAPACITY];
        let mut expected = Vec::new();
        let mut len = 0;
        for (part, channel, house_m7) in BANKS
            .into_iter()
            .map(|(part, house)| (part, Channel::One, house))
            .chain([(Part::Bass, Channel::Two, false)])
        {
            for (_, slot) in super::super::pattern::Slot::KEYS {
                let at = Address {
                    house_m7,
                    part,
                    channel,
                    slot,
                    bar: 0,
                    step: 0,
                };
                let clip = slot.factory_clip(part, channel, house_m7);
                let mut roll = Roll::new(Options::INITIAL, u32::from(at.bar_id()), at, clip, &pool);
                while !roll.advance(&pool) {}
                assert!(pool.keep(at, clip.bars));
                for bar in 0..clip.bars {
                    for step in 0..16 {
                        let address = Address { bar, step, ..at };
                        let data = pool.step(address);
                        expected.push((
                            address,
                            data.mask,
                            data.notes().collect::<Vec<_>>(),
                            data.slide(),
                            data.tied(),
                        ));
                    }
                }
                len = commit(&pool, saved, &mut bytes);
            }
        }
        let cold = Box::leak(Box::new(SavedSteps::new()));
        cold.install(split(&bytes[..len]).expect("last save").0);
        let after = Edits::with_saved(cold);
        for (at, mask, notes, slide, tied) in expected {
            let data = after.step(at);
            assert_eq!(
                (
                    data.mask,
                    data.notes().collect::<Vec<_>>(),
                    data.slide(),
                    data.tied()
                ),
                (mask, notes, slide, tied)
            );
        }
        let other_strip = Address {
            house_m7: false,
            part: Part::Bass,
            channel: Channel::Three,
            slot: super::super::pattern::Slot::FIRST,
            bar: 0,
            step: 0,
        };
        assert!(!after.step(other_strip).edited());
    }

    #[test]
    fn unsaved_changes_and_previews_do_not_modify_the_committed_bank() {
        let saved = Box::leak(Box::new(SavedSteps::new()));
        let pool = Edits::with_saved(saved);
        let at = Address {
            house_m7: false,
            channel: Channel::Three,
            part: Part::Polysynth,
            slot: super::super::pattern::Slot::FIRST,
            bar: 0,
            step: 7,
        };
        let mut bytes = vec![0; CAPACITY];
        for number in [60, 64, 67] {
            assert!(pool.write(
                at,
                Note {
                    number,
                    velocity: 105
                },
                false
            ));
        }
        let len = commit(&pool, saved, &mut bytes);
        let first = bytes[..len].to_vec();
        assert!(pool.write(
            at,
            Note {
                number: 71,
                velocity: 90
            },
            false
        ));
        assert_eq!(saved.step(at).notes().count(), 3);
        assert_eq!(pool.step(at).notes().count(), 4);
        assert!(encode(&pool, &Song::INITIAL, &mut [0; EDIT_HEADER.len()]).is_none());
        assert_eq!(saved.step(at).notes().count(), 3);
        assert!(pool.restore(at));
        let mut roll = Roll::new(
            Options::INITIAL,
            9,
            at,
            at.slot.clip(at.part, at.channel),
            &pool,
        );
        while !roll.advance(&pool) {}
        let len = encode(&pool, &Song::INITIAL, &mut bytes).expect("explicit save");
        assert_eq!(&bytes[..len], first);
        assert!(split(&bytes[..len - 1]).is_none());
        bytes[6] ^= 1;
        assert!(split(&bytes[..len]).is_none());
    }
}
