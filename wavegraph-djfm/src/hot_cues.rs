//! A write-back cache for main cues and hot cues. The service and USB futures
//! share a single CPU0 task. Neither holds an archive borrow across a yield.
//! Audio jobs and interrupt handlers never touch the archive or the flash.

use fm1_audio::{Refill, RefillInterval};
use wavegraph_dj_core::{Cues, Key};
use wavegraph_rbox::cues::HotCues;

// The DJC1 owner stays the same. Distinguish the two complete layouts
// by length. Each old row has a 12-byte volume and track ID, a pad mask,
// and eight little-endian u32 positions. Append the main position and a
// presence byte. This keeps frame zero distinct from an unset main cue.
const COUNT: usize = 32;
type Id = [u8; 12];
const LEGACY: usize = 45;
const MAIN: usize = LEGACY + 4;
const WIDTH: usize = MAIN + 1;
type Row = [u8; WIDTH];

// Earlier versions zeroed the frame word of an absent pad. All ones in
// an *absent* pad keeps a cleared bank authoritative, even when empty.
// The presence bit still makes every occupied frame unambiguous, even
// zero or u32::MAX. Older players see these pads as empty.
const CLEARED: [u8; 4] = u32::MAX.to_le_bytes();

fn occupied(row: &Row) -> bool {
    row[MAIN] != 0 || has_bank(row)
}

// A saved main cue alone still permits an import.
fn has_bank(row: &Row) -> bool {
    row[12] != 0 || row[13..LEGACY].as_chunks::<4>().0.contains(&CLEARED)
}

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
    // Each deck has a snapshot. Include edits made while the USB task
    // yields to playback, even when the volume has no usable serial.
    blocked: [u8; 2],
}

impl Book {
    const EMPTY: Self = Self {
        rows: [[0; WIDTH]; COUNT],
        dirty: [false; COUNT],
        active: [None; 2],
        blocked: [0; 2],
    };

    // Only a blank slot or a complete record permits SAVE. A failed
    // read can leave partial data, even for a known slot.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "All offsets are bounded by the fixed 32-row archive."
    )]
    fn finish_load(&mut self, loaded: Option<Option<usize>>) -> bool {
        if loaded == Some(Some(COUNT * WIDTH)) && self.rows.iter().all(|row| row[MAIN] <= 1) {
            return true;
        }
        let bytes = self.rows.as_flattened_mut();
        if loaded == Some(Some(COUNT * LEGACY)) {
            // Expand from the end so the longer rows cannot overwrite
            // unread input. A migration alone never schedules a write.
            for i in (0..COUNT).rev() {
                let from = i * LEGACY;
                let to = i * WIDTH;
                bytes.copy_within(from..from + LEGACY, to);
                bytes[to + LEGACY..to + WIDTH].fill(0);
            }
            return true;
        }
        bytes.fill(0);
        loaded == Some(None)
    }

    fn touch(&mut self, i: usize) {
        // Most recent first. A lookup updates RAM order, never dirties
        // a clean book or forces a write on its own.
        self.rows[..=i].rotate_right(1);
        self.dirty[..=i].rotate_right(1);
    }

    fn find(&self, id: Id) -> Option<usize> {
        self.rows.iter().position(|r| occupied(r) && r[..12] == id)
    }

    fn attach(&mut self, deck: usize, serial: Option<u32>, fingerprint: u64) -> Cues {
        self.blocked[deck] = 0;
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
            if has_bank(row) {
                self.blocked[deck] = u8::MAX;
            }
            let frames = row[13..MAIN].as_chunks::<4>().0;
            if row[MAIN] != 0 {
                let frame = u32::from_le_bytes(frames[8]);
                let _ = cues.press(Key::Master, false, u64::from(frame));
                let _ = cues.release(Key::Master);
            }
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

    fn needs_bank(&self, deck: usize) -> bool {
        self.blocked[deck] != u8::MAX
    }

    // USB yields while reading the export and opening the decoder. An
    // edit on either deck during that wait wins over the arriving list.
    // A second import of the same recording reuses the first one's row.
    fn import(
        &mut self,
        deck: usize,
        points: HotCues,
        rate: u32,
        length: u32,
    ) -> (Imported, Change) {
        let mut pads = Imported::from_ms(points, rate, length);
        let existing = self.active[deck].and_then(|id| self.find(id));
        let mut change = Change::Unchanged;
        for (i, frame) in pads.0.iter_mut().enumerate() {
            if self.blocked[deck] & (1 << i) != 0 {
                *frame = None;
            } else if let Some(index) = existing {
                let row = &self.rows[index];
                let word = row[13..LEGACY].as_chunks::<4>().0[i];
                if row[12] & (1 << i) != 0 {
                    *frame = Some(u32::from_le_bytes(word));
                } else if word == CLEARED {
                    *frame = None;
                } else if frame.is_some() {
                    change = Change::Staged;
                }
            } else if frame.is_some() {
                change = Change::Staged;
            }
        }
        if change == Change::Staged {
            // Reserve one row for the entire bank. A full archive or a
            // volume without a serial still gives this deck playable cues.
            if let Some(index) = self.reserve(deck) {
                self.touch(index);
                let row = &mut self.rows[0];
                for (i, frame) in pads.0.iter().enumerate() {
                    if let Some(value) = frame {
                        row[12] |= 1 << i;
                        row[13..LEGACY].as_chunks_mut::<4>().0[i] = value.to_le_bytes();
                    }
                }
                self.dirty[0] = true;
            } else {
                change = Change::Volatile;
            }
        }
        self.blocked[deck] = u8::MAX;
        (pads, change)
    }

    fn detach(&mut self) {
        self.active = [None; 2];
    }

    fn vacant(&self) -> Option<usize> {
        self.rows.iter().position(|r| !occupied(r)).or_else(|| {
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

    fn reserve(&mut self, deck: usize) -> Option<usize> {
        let id = self.active[deck]?;
        if let Some(index) = self.find(id) {
            return Some(index);
        }
        let index = self.vacant()?;
        self.rows[index] = [0; WIDTH];
        self.rows[index][..12].copy_from_slice(&id);
        Some(index)
    }

    // Merge only the changed marker. A second deck with the same
    // recording can have an older snapshot of every other marker.
    fn edit(&mut self, deck: usize, key: Key, frame: Option<u64>) -> Option<()> {
        let (index, mask, bit) = match key {
            Key::Master => (8, MAIN, 1),
            Key::Pad(slot @ 0..=7) => (usize::from(slot), 12, 1_u8 << slot),
            Key::Pad(_) => return None,
        };
        let frame = frame.map(u32::try_from).transpose().ok()?;
        if matches!(key, Key::Pad(_)) {
            self.blocked[deck] |= bit;
        }
        if frame.is_none() && self.find(self.active[deck]?).is_none() {
            return Some(());
        }
        let i = self.reserve(deck)?;
        self.touch(i);
        let row = &mut self.rows[0];
        if frame.is_some() {
            row[mask] |= bit;
        } else {
            row[mask] &= !bit;
        }
        row[13..MAIN].as_chunks_mut::<4>().0[index] = match frame {
            Some(frame) => frame.to_le_bytes(),
            None if mask == 12 => CLEARED,
            None => [0; 4],
        };
        if !occupied(row) {
            row.fill(0);
        }
        self.dirty[0] = true;
        Some(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Change {
    Unchanged,
    Staged,
    Volatile,
}

/// Defaults in decoded frames. Fill only vacant pads. Replaying a press
/// on an occupied pad would recall it and could take over a live preview.
pub(crate) struct Imported([Option<u32>; 8]);

impl Imported {
    // Convert outside the panel lock. A millisecond is rate / 1000
    // source frames. Add half the divisor to round once to the nearest
    // frame. Tempo changes and DAC resampling never enter a stored cue.
    pub(crate) fn from_ms(points: HotCues, rate: u32, length: u32) -> Self {
        Self(points.map(|time| {
            let scaled = u64::from(time?).saturating_mul(u64::from(rate));
            let frame = u32::try_from(scaled.saturating_add(500) / 1000).ok()?;
            // Some compressed streams have no frame count until EOF.
            (length == 0 || frame < length).then_some(frame)
        }))
    }

    pub(crate) fn apply(&self, cues: &mut Cues) {
        for slot in 0..8 {
            if let Some(frame) = self.0[usize::from(slot)]
                && cues.hot(slot).is_none()
            {
                let key = Key::Pad(slot);
                let _ = cues.press(key, false, u64::from(frame));
                let _ = cues.release(key);
            }
        }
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
    use super::{Book, COUNT, Change, HotCues, Imported, Row, Save};
    use fm1::{
        Cpu0,
        storage::{MAX_LEN, StoragePort, Store},
    };
    use static_cell::ConstStaticCell;
    use wavegraph_dj_core::{Cues, Key};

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

        pub(crate) fn attach(
            &mut self,
            deck: usize,
            volume: Option<u32>,
            track: u64,
        ) -> (Cues, bool) {
            let cues = self.book.attach(deck, volume, track);
            (cues, self.book.needs_bank(deck))
        }

        pub(crate) fn import(
            &mut self,
            deck: usize,
            points: HotCues,
            rate: u32,
            length: u32,
        ) -> (Imported, Change) {
            let (pads, change) = self.book.import(deck, points, rate, length);
            if change == Change::Staged && !self.writable {
                (pads, Change::Volatile)
            } else {
                (pads, change)
            }
        }

        pub(crate) fn detach(&mut self) {
            self.book.detach();
        }

        pub(crate) fn edit(&mut self, deck: usize, key: Key, frame: Option<u64>) -> bool {
            self.book.edit(deck, key, frame).is_some() && self.writable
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
    fn imported_points_use_source_frames_without_starting_a_preview_or_save() {
        let mut book = Book::EMPTY;
        let mut points = [None; 8];
        points[0] = Some(0);
        points[2] = Some(5);
        points[5] = Some(u32::MAX);
        points[6] = Some(1001);
        points[7] = Some(1000);
        for (deck, rate, rounded) in [(0, 44_100, 221), (1, 48_000, 240)] {
            let mut cues = book.attach(deck, None, 42);
            book.import(deck, points, rate, rate + 1).0.apply(&mut cues);
            assert_eq!(cues.hot(0), Some(0));
            assert_eq!(cues.hot(2), Some(rounded));
            assert_eq!(cues.hot(5), None);
            assert_eq!(cues.hot(6), None);
            assert_eq!(cues.hot(7), Some(u64::from(rate)));
            assert_eq!(cues.master(), None);
            assert!(!cues.previewing());
            let jump = cues.press(Key::Pad(7), false, 99).expect("recall");
            assert_eq!(jump.target, u64::from(rate));
            assert!(jump.playing);
        }
        assert_eq!(book.rows, Book::EMPTY.rows);
        assert!(!book.dirty.contains(&true));
    }

    #[test]
    fn a_miss_caches_the_whole_bank_and_a_hit_never_schedules_a_write() {
        let mut book = Book::EMPTY;
        let mut points = [None; 8];
        points[0] = Some(0);
        points[7] = Some(1250);
        book.attach(0, Some(7), 42);
        book.edit(0, Key::Master, Some(123)).expect("main");
        let mut cues = book.attach(0, Some(7), 42);
        book.dirty.fill(false);
        assert!(book.needs_bank(0));
        let (pads, change) = book.import(0, points, 48_000, 60_001);
        assert_eq!(change, Change::Staged);
        pads.apply(&mut cues);
        assert!(book.dirty[0]);
        assert_eq!(cues.master(), Some(123));
        assert_eq!((cues.hot(0), cues.hot(7)), (Some(0), Some(60_000)));

        let mut loaded = Book::EMPTY;
        loaded.rows = book.rows;
        assert!(loaded.finish_load(Some(Some(COUNT * WIDTH))));
        assert_eq!(loaded.attach(1, Some(7), 42), cues);
        assert!(!loaded.needs_bank(1));
        let (late, change) = loaded.import(1, [Some(1); 8], 48_000, 0);
        assert_eq!(change, Change::Unchanged);
        late.apply(&mut cues);
        assert_eq!(cues.hot(1), None);
        assert!(!loaded.dirty.contains(&true));
        loaded.edit(1, Key::Pad(0), Some(9)).expect("move A");
        loaded.edit(1, Key::Pad(7), None).expect("clear H");
        let after = loaded.attach(0, Some(7), 42);
        assert_eq!((after.hot(0), after.hot(7)), (Some(9), None));
        assert_eq!(after.master(), Some(123));
    }

    #[test]
    fn a_second_deck_finishing_analysis_cannot_overwrite_newer_edits() {
        let mut book = Book::EMPTY;
        let mut a = book.attach(0, Some(7), 42);
        let mut b = book.attach(1, Some(7), 42);
        let points = [Some(1000); 8];
        book.import(0, points, 44_100, 0).0.apply(&mut a);
        book.edit(0, Key::Pad(0), None).expect("clear A");
        book.edit(0, Key::Pad(7), Some(10)).expect("move H");
        book.dirty.fill(false);
        let (late, change) = book.import(1, points, 44_100, 0);
        assert_eq!(change, Change::Unchanged);
        late.apply(&mut b);
        assert_eq!(
            (b.hot(0), b.hot(1), b.hot(7)),
            (None, Some(44_100), Some(10))
        );
        assert_eq!(book.attach(1, Some(7), 42), b);
        assert!(!book.dirty.contains(&true));
    }

    #[test]
    fn unusable_lists_consume_no_rows_or_writes() {
        let mut book = Book::EMPTY;
        for list in [[None; 8], [Some(1000); 8]] {
            book.attach(0, Some(7), 42);
            let (_, change) = book.import(0, list, 48_000, 48_000);
            assert_eq!(change, Change::Unchanged);
            assert_eq!(book.rows, Book::EMPTY.rows);
            assert!(!book.dirty.contains(&true));
        }
        let mut cues = book.attach(0, None, 42);
        let (pads, change) = book.import(0, [Some(5); 8], 48_000, 0);
        assert_eq!(change, Change::Volatile);
        pads.apply(&mut cues);
        assert_eq!(cues.hot(0), Some(240));
        assert_eq!(book.rows, Book::EMPTY.rows);
    }

    #[test]
    fn late_import_preserves_live_preview_saved_main_and_local_overrides() {
        let mut book = Book::EMPTY;
        book.attach(0, Some(1), 42);
        book.edit(0, Key::Master, Some(7)).expect("main");
        let mut cues = book.attach(0, Some(1), 42);
        assert!(book.needs_bank(0));
        let held = Key::Pad(1);
        book.edit(0, held, Some(8)).expect("local");
        let _ = cues.press(held, false, 8);
        let _ = cues.release(held);
        assert!(cues.press(held, false, 0).expect("preview").playing);
        let points = [Some(1000); 8];
        book.import(0, points, 44_100, 0).0.apply(&mut cues);
        assert_eq!(cues.master(), Some(7));
        assert_eq!(cues.hot(1), Some(8));
        assert_eq!(cues.hot(2), Some(44_100));
        assert_eq!(cues.release(held).expect("still held").target, 8);
        // Without a serial even edits that cannot reach flash win the race.
        let mut other = book.attach(1, None, 42);
        assert!(book.edit(1, Key::Pad(2), Some(9)).is_none());
        assert!(book.edit(1, Key::Pad(2), None).is_none());
        book.import(1, points, 48_000, 0).0.apply(&mut other);
        assert_eq!(other.hot(2), None);
        assert_eq!(other.hot(1), Some(48_000));
    }

    #[test]
    fn even_an_empty_edited_bank_wins_over_a_new_export() {
        let mut book = Book::EMPTY;
        let mut points = [None; 8];
        points[7] = Some(0);
        let mut cues = book.attach(0, Some(7), 42);
        book.import(0, points, 48_000, 0).0.apply(&mut cues);
        assert_eq!(cues.hot(7), Some(0));
        book.edit(0, Key::Pad(7), None).expect("hide H");
        assert!(book.dirty[0]);
        let mut loaded = Book::EMPTY;
        loaded.rows = book.rows;
        assert!(loaded.finish_load(Some(Some(COUNT * WIDTH))));
        points[1] = Some(1234);
        let mut restored = loaded.attach(1, Some(7), 42);
        assert!(!loaded.needs_bank(1));
        let (late, change) = loaded.import(1, points, 48_000, 0);
        assert_eq!(change, Change::Unchanged);
        late.apply(&mut restored);
        assert_eq!(restored.hot(7), None);
        assert_eq!(restored.hot(1), None);
        assert!(!loaded.dirty.contains(&true));
        loaded.edit(1, Key::Pad(7), Some(0)).expect("replace H");
        assert_eq!(loaded.attach(0, Some(7), 42).hot(7), Some(0));
        let mut other = loaded.attach(1, Some(7), 43);
        loaded.import(1, points, 48_000, 0).0.apply(&mut other);
        assert_eq!(other.hot(7), Some(0));
    }

    #[test]
    fn only_blank_or_complete_cue_records_allow_saving() {
        let mut book = Book::EMPTY;
        let len = book.rows.as_flattened().len();
        book.rows[0][12] = 1;
        assert!(book.finish_load(Some(Some(len))));
        assert_eq!(book.rows[0][12], 1);
        book.rows[0][MAIN] = 2;
        assert!(!book.finish_load(Some(Some(len))));
        assert_eq!(book.rows, Book::EMPTY.rows);
        for loaded in [None, Some(Some(0)), Some(Some(45)), Some(Some(2048))] {
            book.rows[0][12] = 1;
            assert!(!book.finish_load(loaded));
            assert_eq!(book.rows, Book::EMPTY.rows);
        }
        assert!(book.finish_load(Some(None)));
    }

    #[test]
    fn load_all_legacy_rows_before_saving_a_main_cue() {
        let mut book = Book::EMPTY;
        let bytes = book.rows.as_flattened_mut();
        bytes.fill(0xa5);
        let (rows, _) = bytes[..COUNT * LEGACY].as_chunks_mut::<LEGACY>();
        for (n, row) in rows.iter_mut().enumerate() {
            let track = u64::try_from(n).expect("small fixture");
            row[..4].copy_from_slice(&7_u32.to_le_bytes());
            row[4..12].copy_from_slice(&track.to_le_bytes());
            row[12] = 0xff;
            for (i, frame) in row[13..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let value = u32::try_from(n * 8 + i).expect("fixture position");
                *frame = value.to_le_bytes();
            }
        }
        assert!(book.finish_load(Some(Some(COUNT * LEGACY))));
        for track in 0..32 {
            let cues = book.attach(0, Some(7), track);
            assert_eq!(cues.master(), None);
            for pad in 0..8 {
                assert_eq!(cues.hot(pad), Some(track * 8 + u64::from(pad)));
            }
        }
        assert!(!book.dirty.contains(&true));
        book.edit(0, Key::Master, Some(0)).expect("main at zero");
        let mut loaded = Book::EMPTY;
        loaded.rows = book.rows;
        assert!(loaded.finish_load(Some(Some(COUNT * WIDTH))));
        let cues = loaded.attach(1, Some(7), 31);
        assert_eq!(cues.master(), Some(0));
        assert_eq!(cues.hot(7), Some(255));
        assert!(!cues.previewing());
        assert_eq!(loaded.attach(0, Some(7), 0).hot(0), Some(0));
    }

    #[test]
    fn main_cue_survives_the_last_pad_clear_and_merges_across_decks() {
        let mut book = Book::EMPTY;
        book.attach(0, Some(7), 42);
        book.attach(1, Some(7), 42);
        book.edit(0, Key::Master, Some(0)).expect("main only");
        book.edit(1, Key::Pad(7), Some(12)).expect("pad eight");
        book.edit(0, Key::Master, Some(1234)).expect("move main");
        let cues = book.attach(1, Some(7), 42);
        assert_eq!(cues.master(), Some(1234));
        assert_eq!(cues.hot(7), Some(12));
        book.edit(1, Key::Pad(7), None).expect("clear last pad");
        book.detach();
        let mut cues = book.attach(0, Some(7), 42);
        assert_eq!(cues.master(), Some(1234));
        assert_eq!(cues.hot(7), None);
        assert!(!cues.previewing());
        let jump = cues.press(Key::Master, true, 9000).expect("return");
        assert_eq!(jump.target, 1234);
        assert!(!jump.playing);
        assert!(book.edit(0, Key::Master, Some(u64::MAX)).is_none());
        assert_eq!(book.attach(1, Some(8), 42), Cues::EMPTY);
        assert_eq!(book.attach(0, Some(7), 42).master(), Some(1234));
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
        book.edit(0, Key::Pad(0), Some(0)).expect("frame zero");
        book.edit(0, Key::Pad(7), Some(88_200)).expect("pad eight");
        book.detach();
        assert!(book.edit(0, Key::Pad(0), None).is_none());

        let mut loaded = Book::EMPTY;
        loaded
            .rows
            .as_flattened_mut()
            .copy_from_slice(book.rows.as_flattened());
        assert_eq!(loaded.attach(0, Some(11), track), Cues::EMPTY);
        assert_eq!(loaded.attach(0, None, track), Cues::EMPTY);
        assert!(loaded.edit(0, Key::Pad(0), Some(1)).is_none());
        let mut cues = loaded.attach(1, Some(10), track);
        assert_eq!(cues.master(), None);
        assert_eq!(cues.hot(0), Some(0));
        assert_eq!(cues.hot(7), Some(88_200));
        assert!(!cues.previewing());
        assert!(cues.press(Key::Pad(0), false, 9).is_some());
        assert!(!loaded.dirty.contains(&true));
        loaded.edit(1, Key::Pad(0), None).expect("clear one");
        let cues = loaded.attach(0, Some(10), track);
        assert_eq!(cues.hot(0), None);
        assert_eq!(cues.hot(7), Some(88_200));
        loaded.edit(0, Key::Pad(7), None).expect("clear last");
        assert_eq!(loaded.attach(0, Some(10), track), Cues::EMPTY);
        assert!(!loaded.needs_bank(0));
        assert!(loaded.dirty[0]);
    }

    #[test]
    fn edits_merge_by_pad_and_reject_out_of_range_data() {
        let mut book = Book::EMPTY;
        book.attach(0, Some(10), 17);
        book.attach(1, Some(10), 17);
        book.edit(0, Key::Pad(1), Some(111)).expect("A");
        book.edit(1, Key::Pad(2), Some(222)).expect("B");
        assert!(book.edit(0, Key::Pad(1), Some(u64::MAX)).is_none());
        assert!(book.edit(0, Key::Pad(8), None).is_none());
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
            book.edit(0, Key::Pad(0), Some(track)).expect("free row");
        }
        book.attach(0, Some(2), 0);
        assert!(book.edit(0, Key::Pad(0), Some(12)).is_none());
        let before = book.rows;
        let mut cues = book.attach(0, Some(2), 1);
        let (pads, change) = book.import(0, [Some(750); 8], 48_000, 0);
        assert_eq!(change, Change::Volatile);
        pads.apply(&mut cues);
        assert_eq!(cues.hot(7), Some(36_000));
        assert_eq!(book.rows, before);
        book.dirty.fill(false);
        book.attach(1, Some(1), 0);
        for track in 1..32 {
            book.attach(0, Some(1), track);
        }
        book.attach(0, Some(2), 0);
        book.edit(0, Key::Pad(0), Some(12))
            .expect("evict track one");
        assert_eq!(book.attach(1, Some(1), 0).hot(0), Some(0));
        assert_eq!(book.attach(1, Some(1), 1), Cues::EMPTY);
        assert_eq!(book.attach(1, Some(2), 0).hot(0), Some(12));
    }
}
