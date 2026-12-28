//! A small write-back cache for USB hot cues. The service and USB futures
//! share a single CPU0 task. Neither holds an archive borrow across a yield.
//! Audio jobs and interrupt handlers never touch the archive or the flash.

use fm1_audio::{Refill, RefillInterval};
use wavegraph_dj_core::{Cues, Key};

// The owner tag also versions this layout. Each row has the FAT volume
// serial, an eight-byte track fingerprint, one occupancy bit per pad, and
// eight little-endian u32 source frames. A clear mask means a free row.
// Frame zero is a real marker. No native struct padding reaches flash.
const COUNT: usize = 32;
type Id = [u8; 12];
type Row = [u8; 45];

/// Use the file probe already required for assignment. The 64-bit FNV-1a
/// recurrence folds each byte with XOR, then multiplies modulo 2^64.
/// Ignore leading slashes and ASCII case as the catalog and Files can
/// spell the same path differently. The fixed-width suffix separates
/// lengths and headers. Replaced files can still share all three.
pub(crate) fn fingerprint(path: &str, size: u64, header: &[u8; 12]) -> u64 {
    path.trim_start_matches('/')
        .bytes()
        .map(|b| b.to_ascii_lowercase())
        .chain(size.to_le_bytes())
        .chain(header.iter().copied())
        .fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
}

struct Book {
    rows: [Row; COUNT],
    dirty: [bool; COUNT],
    active: [Option<Id>; 2],
}

impl Book {
    const EMPTY: Self = Self {
        rows: [[0; 45]; COUNT],
        dirty: [false; COUNT],
        active: [None; 2],
    };

    // Only a blank slot or a complete record of this version permits
    // SAVE. A failed read can leave partial data, even for a known slot.
    fn finish_load(&mut self, loaded: Option<Option<usize>>) -> bool {
        if loaded == Some(Some(self.rows.as_flattened().len())) {
            return true;
        }
        self.rows.as_flattened_mut().fill(0);
        loaded == Some(None)
    }

    fn touch(&mut self, i: usize) {
        // Most recent first. A lookup updates RAM order, never dirties
        // a clean book or forces a write on its own.
        self.rows[..=i].rotate_right(1);
        self.dirty[..=i].rotate_right(1);
    }

    fn find(&self, id: Id) -> Option<usize> {
        self.rows.iter().position(|r| r[12] != 0 && r[..12] == id)
    }

    fn attach(&mut self, deck: usize, serial: Option<u32>, fingerprint: u64) -> Cues {
        self.active[deck] = serial.map(|volume| {
            let mut id = [0; 12];
            id[..4].copy_from_slice(&volume.to_le_bytes());
            id[4..].copy_from_slice(&fingerprint.to_le_bytes());
            id
        });
        let mut cues = Cues::EMPTY;
        if let Some(i) = self.active[deck].and_then(|id| self.find(id)) {
            self.touch(i);
            let row = &self.rows[0];
            let frames = row[13..].as_chunks::<4>().0;
            for slot in 0..8 {
                if row[12] & (1 << slot) != 0 {
                    let frame = u32::from_le_bytes(frames[usize::from(slot)]);
                    let key = Key::Pad(slot);
                    let _ = cues.press(key, false, u64::from(frame));
                    let _ = cues.release(key);
                }
            }
        }
        cues
    }

    fn detach(&mut self) {
        self.active = [None; 2];
    }

    fn vacant(&self) -> Option<usize> {
        self.rows.iter().position(|r| r[12] == 0).or_else(|| {
            (0..COUNT).rev().find(|&i| {
                !self.dirty[i]
                    && !self
                        .active
                        .iter()
                        .flatten()
                        .any(|id| self.rows[i][..12] == *id)
            })
        })
    }

    // Apply only the pad that changed. A second deck with the same track
    // can have a different live snapshot. Never overwrite its other pads.
    fn edit(&mut self, deck: usize, slot: u8, frame: Option<u64>) -> Option<()> {
        let id = self.active[deck]?;
        if slot >= 8 {
            return None;
        }
        let frame = frame.map(u32::try_from).transpose().ok()?;
        let i = match self.find(id) {
            Some(i) => i,
            None if frame.is_none() => return Some(()),
            None => {
                let i = self.vacant()?;
                self.rows[i] = [0; 45];
                self.rows[i][..12].copy_from_slice(&id);
                i
            }
        };
        self.touch(i);
        let row = &mut self.rows[0];
        let bit = 1_u8 << slot;
        if frame.is_some() {
            row[12] |= bit;
        } else {
            row[12] &= !bit;
        }
        row[13..].as_chunks_mut::<4>().0[usize::from(slot)] = frame.unwrap_or(0).to_le_bytes();
        if row[12] == 0 {
            row.fill(0);
        }
        self.dirty[0] = true;
        Some(())
    }
}

/// Keep the DAC running during a stopped save. A silent write replaces
/// only one half of the DMA buffer. An odd number of releases changes
/// the writable half, so require a pair of confirmed, distinct writes.
#[derive(Default)]
pub(crate) struct Silence {
    previous: bool,
}

impl Silence {
    pub(crate) fn ready(&mut self, parked: bool, result: Refill, gap: RefillInterval) -> bool {
        match result {
            Refill::WouldBlock => false,
            Refill::Late => {
                // A partial write advances the timing baseline.
                self.previous = false;
                false
            }
            Refill::Written => {
                let other = matches!(gap, RefillInterval::Elapsed(n) if n.get() % 2 == 1);
                let ready = parked && self.previous && other;
                self.previous = true;
                ready
            }
        }
    }
}

// The deck meters omit master effects. Check both final Q23 channels,
// treating residuals below 256 / 2^23 (about -90 dBFS) as silence.
pub(crate) fn quiet(pcm: &fm1_audio::OutputBlock) -> bool {
    pcm.as_flattened().iter().all(|x| x.unsigned_abs() < 256)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Save {
    Clean,
    Dirty(u16),
    Requested,
    Muting,
    Muted,
    Failed,
}

impl Save {
    // At 128 frames per block and 44.1 kHz, 1024 quiet blocks span
    // 2.97 s, longer than a four-beat echo at 90 BPM (2.67 s).
    // Only the existing stopped, parked path can authorize a write.
    pub(crate) fn observe(self, quiet: bool) -> Self {
        match self {
            Self::Dirty(_) if !quiet => Self::Dirty(0),
            Self::Dirty(1023) => Self::Requested,
            Self::Dirty(n) => Self::Dirty(n.saturating_add(1)),
            state => state,
        }
    }

    pub(crate) fn edited(self) -> Self {
        // Leave a write failure visible until an explicit retry.
        if self == Self::Failed {
            self
        } else {
            Self::Dirty(0)
        }
    }

    pub(crate) fn busy(self) -> bool {
        self == Self::Requested || self.paused()
    }

    // The radio can still deliver PLAY after the panel requests a
    // write. Recheck both before parking and before touching flash.
    // A missing DMA interrupt must never block controls indefinitely.
    pub(crate) fn poll(self, stopped: bool, now: u32, started: &mut u32) -> Self {
        match self {
            Self::Requested | Self::Muted if !stopped => Self::Dirty(0),
            Self::Requested => {
                *started = now;
                Self::Muting
            }
            Self::Muting if now.wrapping_sub(*started) >= 100 => Self::Failed,
            state => state,
        }
    }

    pub(crate) fn paused(self) -> bool {
        matches!(self, Self::Muting | Self::Muted)
    }
}

#[cfg(target_os = "none")]
pub(crate) use device::{Archive, Shared};

#[cfg(target_os = "none")]
mod device {
    use super::{Book, COUNT, Row, Save};
    use fm1::{
        Cpu0,
        storage::{MAX_LEN, StoragePort, Store},
    };
    use static_cell::ConstStaticCell;
    use wavegraph_dj_core::Cues;

    pub(crate) type Shared = core::cell::RefCell<Archive>;

    // Leave the synth's normal slot zero alone. Never reclaim a foreign slot.
    const SLOT: u8 = 1;
    const _: () = assert!(size_of::<[Row; COUNT]>() <= MAX_LEN);

    pub(crate) struct Archive {
        port: Cpu0<StoragePort>,
        writable: bool,
        book: &'static mut Book,
    }

    fn open(port: &mut StoragePort) -> Option<Store<'_>> {
        // SAFETY: DJFM links fm1-storage.x and starts through the BSP RAM
        // bootstrap. CPU1 is held at load and uses the managed worker's
        // idle checkpoint at save. Only CPU0's service owns storage. SPI0
        // is reserved for flash. The LCD, radio, USB and audio transfers
        // use SRAM, and no independent handler redirects the worker.
        unsafe { port.open(*b"DJC1") }.ok()
    }

    impl Archive {
        #[inline(never)]
        pub(crate) fn load(board: &fm1::Board) -> Self {
            static BOOK: ConstStaticCell<Book> = ConstStaticCell::new(Book::EMPTY);
            let book = BOOK.take();
            let mut port = board.take_storage().expect("one flash owner");
            let bytes = book.rows.as_flattened_mut();
            let loaded = open(&mut port).and_then(|mut store| store.load(SLOT, bytes).ok());
            let writable = book.finish_load(loaded);
            Self {
                port: port.into(),
                writable,
                book,
            }
        }

        /// End cue access before the Hub uses the same port. A failed cue
        /// probe disables writes to the cue slot alone.
        #[cfg(djfm_hub)]
        pub(crate) fn into_flash(self) -> StoragePort {
            self.port.into_inner()
        }

        pub(crate) fn attach(&mut self, deck: usize, volume: Option<u32>, track: u64) -> Cues {
            self.book.attach(deck, volume, track)
        }

        pub(crate) fn detach(&mut self) {
            self.book.detach();
        }

        pub(crate) fn edit(&mut self, deck: usize, pad: u8, frame: Option<u64>) -> bool {
            self.book.edit(deck, pad, frame).is_some() && self.writable
        }

        #[inline(never)]
        pub(crate) fn save(&mut self) -> Save {
            if self.writable
                && let Some(mut store) = open(&mut self.port)
                && store.save(SLOT, self.book.rows.as_flattened()).is_ok()
            {
                self.book.dirty.fill(false);
                Save::Clean
            } else {
                Save::Failed
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_blank_or_complete_cue_records_allow_saving() {
        let mut book = Book::EMPTY;
        let len = book.rows.as_flattened().len();
        book.rows[0][12] = 1;
        assert!(book.finish_load(Some(Some(len))));
        assert_eq!(book.rows[0][12], 1);
        for loaded in [None, Some(Some(0)), Some(Some(45)), Some(Some(2048))] {
            book.rows[0][12] = 1;
            assert!(!book.finish_load(loaded));
            assert_eq!(book.rows, Book::EMPTY.rows);
        }
        assert!(book.finish_load(Some(None)));
    }

    #[test]
    fn a_reload_restores_only_the_markers_for_that_volume_and_recording() {
        let mut book = Book::EMPTY;
        let header = [1; 12];
        let track = fingerprint("/Music/Set.MP3", 8123, &header);
        assert_eq!(track, fingerprint("music/set.mp3", 8123, &header));
        assert_ne!(track, fingerprint("other/set.mp3", 8123, &header));
        assert_ne!(track, fingerprint("music/set.mp3", 8124, &header));
        assert_ne!(track, fingerprint("music/set.mp3", 8123, &[2; 12]));
        assert_eq!(book.attach(0, Some(10), track), Cues::EMPTY);
        book.edit(0, 0, Some(0)).expect("frame zero");
        book.edit(0, 7, Some(88_200)).expect("pad eight");
        book.detach();
        assert!(book.edit(0, 0, None).is_none());

        let mut loaded = Book::EMPTY;
        loaded
            .rows
            .as_flattened_mut()
            .copy_from_slice(book.rows.as_flattened());
        assert_eq!(loaded.attach(0, Some(11), track), Cues::EMPTY);
        assert_eq!(loaded.attach(0, None, track), Cues::EMPTY);
        assert!(loaded.edit(0, 0, Some(1)).is_none());
        let mut cues = loaded.attach(1, Some(10), track);
        assert_eq!(cues.master(), None);
        assert_eq!(cues.hot(0), Some(0));
        assert_eq!(cues.hot(7), Some(88_200));
        assert!(!cues.previewing());
        assert!(cues.press(Key::Pad(0), false, 9).is_some());
        assert!(!loaded.dirty.contains(&true));
        loaded.edit(1, 0, None).expect("clear one");
        let cues = loaded.attach(0, Some(10), track);
        assert_eq!(cues.hot(0), None);
        assert_eq!(cues.hot(7), Some(88_200));
        loaded.edit(0, 7, None).expect("clear last");
        assert_eq!(loaded.rows[0], [0; 45]);
        assert!(loaded.dirty[0]);
    }

    #[test]
    fn edits_merge_by_pad_and_reject_out_of_range_data() {
        let mut book = Book::EMPTY;
        book.attach(0, Some(10), 17);
        book.attach(1, Some(10), 17);
        book.edit(0, 1, Some(111)).expect("A");
        book.edit(1, 2, Some(222)).expect("B");
        assert!(book.edit(0, 1, Some(u64::MAX)).is_none());
        assert!(book.edit(0, 8, None).is_none());
        let cues = book.attach(1, Some(10), 17);
        assert_eq!(cues.hot(1), Some(111));
        assert_eq!(cues.hot(2), Some(222));
    }

    #[test]
    fn require_both_silent_halves_and_the_worker_slot() {
        use core::num::NonZeroU32;
        let mut silence = Silence::default();
        let one = RefillInterval::Elapsed(NonZeroU32::MIN);
        let two = RefillInterval::Elapsed(NonZeroU32::new(2).expect("two"));
        assert!(!silence.ready(true, Refill::Written, one));
        assert!(!silence.ready(true, Refill::Written, two));
        assert!(!silence.ready(true, Refill::Written, RefillInterval::Uncertain));
        assert!(!silence.ready(false, Refill::Written, one));
        assert!(!silence.ready(true, Refill::Late, one));
        assert!(!silence.ready(true, Refill::Written, one));
        assert!(!silence.ready(true, Refill::WouldBlock, RefillInterval::First));
        assert!(silence.ready(true, Refill::Written, one));
    }

    #[test]
    fn cancel_on_play_and_timeout_without_flash_authorization() {
        let mut start = 0;
        let request = Save::Requested;
        assert_eq!(request.poll(false, 10, &mut start), Save::Dirty(0));
        assert_eq!(Save::Muted.poll(false, 10, &mut start), Save::Dirty(0));
        assert_eq!(request.poll(true, u32::MAX, &mut start), Save::Muting);
        assert_eq!(Save::Muting.poll(true, 98, &mut start), Save::Muting);
        assert_eq!(Save::Muting.poll(true, 99, &mut start), Save::Failed);
        assert_eq!(Save::Muted.poll(true, 1, &mut start), Save::Muted);
    }

    #[test]
    fn eviction_preserves_unsaved_edits_and_the_other_deck() {
        let mut book = Book::EMPTY;
        for track in 0..32 {
            book.attach(0, Some(1), track);
            book.edit(0, 0, Some(track)).expect("free row");
        }
        book.attach(0, Some(2), 0);
        assert!(book.edit(0, 0, Some(12)).is_none());
        book.dirty.fill(false);
        book.attach(1, Some(1), 0);
        for track in 1..32 {
            book.attach(0, Some(1), track);
        }
        book.attach(0, Some(2), 0);
        book.edit(0, 0, Some(12)).expect("evict track one");
        assert_eq!(book.attach(1, Some(1), 0).hot(0), Some(0));
        assert_eq!(book.attach(1, Some(1), 1), Cues::EMPTY);
        assert_eq!(book.attach(1, Some(2), 0).hot(0), Some(12));
    }
}
