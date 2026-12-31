//! Group the metadata catalog by performer, then show the selected artist's
//! tracks by title. Cache two screens of names and file cursors during
//! each scan so the next screen is already available on the first turn.
//! USB playback gets a turn between batches even when no row matches.
use super::{Command, Icon, Key, Path, ROWS, View, cache::Cache, key_label, label, pdb, snapshot};
use core::{cmp::Ordering, fmt::Write as _};
use fm1_fat32::{BlockDevice, Error, File, Volume};
use heapless::String;

pub(super) type Name = String<{ super::NAME_CELLS }>;

const CACHE: usize = 2 * ROWS;

// Group before folding names into LCD cells. An artist too long
// for a sort key stays ungrouped: never merge artists on a shared prefix.
pub(super) fn artist(raw: &str) -> Name {
    let name = raw.trim();
    if name.eq_ignore_ascii_case("UnknownArtist") || name.eq_ignore_ascii_case("Unknown artist") {
        return Name::new();
    }
    name.try_into().unwrap_or_default()
}

pub(super) fn title(raw: &str) -> Name {
    let name = raw.trim();
    name.try_into().unwrap_or_else(|_| {
        name.chars()
            .take(super::NAME_CELLS)
            .map(super::cell)
            .collect()
    })
}

pub(super) struct Track {
    pub title: Name,
    pub artist: Name,
    pub bpm: u32,
    pub key: String<12>,
    pub path: Path,
    pub analysis: Option<super::analysis::Path>,
}

#[derive(Clone, Copy)]
enum Source {
    Snapshot(snapshot::Cursor),
    Device(pdb::Cursor),
}

impl Source {
    async fn next<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        bytes: &mut pdb::Pages,
        names: &mut pdb::Names,
    ) -> Result<Option<Track>, Error<D::Error>> {
        match self {
            Self::Snapshot(cursor) => cursor.next(volume, &mut bytes[0]).await,
            Self::Device(cursor) => cursor.next(volume, bytes, names).await,
        }
    }
}

#[derive(Clone)]
struct SortKey {
    name: Name,
    // Zero identifies an artist folder. Recordings start at one,
    // so even identically titled mixes have distinct page boundaries.
    ordinal: u32,
}

impl SortKey {
    fn folder(&self) -> bool {
        self.ordinal == 0
    }

    fn order(&self, other: &Self) -> Ordering {
        let folded = |s: &u8| s.to_ascii_lowercase();
        other
            .folder()
            .cmp(&self.folder())
            .then_with(|| {
                self.name
                    .as_bytes()
                    .iter()
                    .map(folded)
                    .cmp(other.name.as_bytes().iter().map(folded))
            })
            .then_with(|| self.ordinal.cmp(&other.ordinal))
    }
}

struct Row {
    sort: SortKey,
    before: Source,
    details: Details,
}

// Artist counts and recording fingerprints are mutually exclusive. Use
// one-byte lengths for these short strings so the tagged representation
// fits the original 32-byte row payload on the FM-1.
enum Details {
    Artist(u32),
    Track(Tags),
}

const _: () = assert!(size_of::<Details>() <= 32);

#[derive(Clone)]
struct Tags {
    id: u32,
    bpm: u32,
    key: Option<Key>,
    extension: String<4, u8>,
}

impl Tags {
    fn new(path: &str, bpm: u32, key: &String<12>) -> Self {
        let bpm = if (1..100_000).contains(&bpm) { bpm } else { 0 };
        let key = Key::from_label(key);
        let id = if bpm == 0 || key.is_none() {
            Cache::id(path)
        } else {
            0
        };
        Self {
            id,
            bpm,
            key,
            extension: extension(path),
        }
    }

    /// Resolve only the missing fields at display time. The catalog has
    /// no FAT size, so a replacement may make this hint stale. LOAD reads
    /// the original export via the row cursor and never uses these hints.
    fn display(&self, cache: &Cache) -> (u32, Option<Key>) {
        let (bpm, key) = cache.lookup(self.id, None);
        (
            if self.bpm == 0 { bpm } else { self.bpm },
            self.key.or_else(|| Key::from_label(key)),
        )
    }
}

// Save a prefix of matching songs, never full file paths. If a title
// exceeds this inline key, stop before that row and let scan read it.
struct Song {
    before: Source,
    ordinal: u32,
    title: String<64>,
    tags: Tags,
}

fn extension(path: &str) -> String<4, u8> {
    path.rsplit('/')
        .next()
        .and_then(|s| s.rsplit_once('.'))
        .map_or_else(String::new, |(_, suffix)| {
            suffix.chars().take(4).map(super::cell).collect()
        })
}

struct Parent {
    before: Source,
    songs: u32,
    artist: Name,
    first: Option<SortKey>,
    page: usize,
    selected: usize,
}

enum Direction {
    Reload,
    Forward,
    Backward,
}

// Only disposable read-ahead belongs here. Keep the selected rows,
// bookmarks, artist index, and analysis hints intact across a refusal.
// A fresh scan starts with invalid page tags even after cancellation.
pub(super) struct Scan {
    bytes: pdb::Pages,
    prefix: heapless::Vec<Song, { ROWS - 1 }>,
    resume: Option<(Source, u32)>,
}

impl Scan {
    const EMPTY: Self = Self {
        bytes: [[0; 4096]; 2],
        prefix: heapless::Vec::new(),
        resume: None,
    };
}

// A catalog scan, a trial decode, and the accepted track's ANLZ read
// run in sequence. None needs space on the USB task's startup stack.
#[allow(
    clippy::large_enum_variant,
    reason = "The backing store is static and all variants reuse the same memory."
)]
pub(super) enum Scratch {
    Browse(Scan),
    #[cfg(any(target_os = "none", test))]
    Check(crate::stream::Trial),
    Analysis {
        deck: usize,
        recording: Path,
        companion: Option<super::analysis::Path>,
        tags: super::analysis::CueBytes,
    },
}

// The cue collector must fit in the existing catalog allocation.
#[cfg(any(target_os = "none", test))]
const _: () = assert!(size_of::<Scratch>() <= size_of::<crate::stream::Trial>() + 8);

impl Scratch {
    fn scan(&mut self) -> &mut Scan {
        if !matches!(self, Self::Browse(_)) {
            *self = Self::Browse(Scan::EMPTY);
        }
        let Self::Browse(scan) = self else {
            unreachable!("restored the catalog pages")
        };
        scan
    }

    #[cfg(any(target_os = "none", test))]
    pub(super) fn trial(&mut self) -> &mut crate::stream::Trial {
        *self = Self::Check(crate::stream::Trial::new());
        let Self::Check(trial) = self else {
            unreachable!("installed the trial decoder")
        };
        trial
    }
}

/// Keep two screens in static RAM, outside the interrupt and worker stacks.
/// A cursor per row recovers both full paths only when LOAD needs them.
pub(crate) struct Catalog {
    pub(super) cache: Cache,
    pub(super) scratch: Scratch,
    names: pdb::Names,
    rows: heapless::Vec<Row, CACHE>,
    first: Option<Source>,
    parent: Option<Parent>,
    more: bool,
    page: usize,
    selected: usize,
    pub active: bool,
    pub available: bool,
    hint: Option<&'static str>,
}

async fn find<D: BlockDevice>(
    volume: &mut Volume<D>,
    path: &str,
) -> Result<Option<File>, Error<D::Error>> {
    match volume.open_file(path).await {
        Ok(file) => Ok(Some(file)),
        Err(Error::NotFound | Error::NotAFile | Error::NotADirectory) => Ok(None),
        Err(e) => Err(e),
    }
}

impl Catalog {
    pub const fn new() -> Self {
        Self {
            cache: Cache::new(),
            scratch: Scratch::Browse(Scan::EMPTY),
            names: pdb::Names::new(),
            rows: heapless::Vec::new(),
            first: None,
            parent: None,
            more: false,
            page: 0,
            selected: 0,
            active: false,
            available: false,
            hint: None,
        }
    }

    /// Prefer the portable export of the OneLibrary database. A normal
    /// dual-format stick can also supply the separate Device Library.
    /// Never try to interpret SQLCipher bytes as a DeviceSQL table.
    pub async fn mount<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
    ) -> Result<(), Error<D::Error>> {
        self.clear();
        self.available = false;
        self.active = false;
        self.hint = None;
        let bytes = &mut self.scratch.scan().bytes;
        if let Some(file) = find(volume, "/tracks.json").await?
            && let Some(cursor) = snapshot::open(volume, file, &mut bytes[0]).await?
        {
            self.available = true;
            if self.start(volume, Source::Snapshot(cursor)).await? {
                return Ok(());
            }
            self.hint = Some("Check tracks.json");
        }
        if find(volume, "/PIONEER/rekordbox/exportLibrary.db")
            .await?
            .is_some()
        {
            self.available = true;
            self.hint = Some("OneLibrary needs tracks.json");
        }
        let bytes = &mut self.scratch.scan().bytes;
        if let Some(file) = find(volume, "/PIONEER/rekordbox/export.pdb").await?
            && let Some(cursor) = pdb::open(volume, file, bytes, &mut self.names).await?
        {
            self.available = true;
            if self.start(volume, Source::Device(cursor)).await? {
                return Ok(());
            }
        }
        self.active = self.available;
        Ok(())
    }

    // Invalidate all bookmarks before reusing the scratch area with a
    // different volume or parser. Keep the drive-scoped analysis hints
    // through rescans. They contain neither file cursors nor handles.
    pub fn clear(&mut self) {
        self.first = None;
        self.names.clear();
        self.cancel_warm();
        self.parent = None;
        self.more = false;
        self.rows.clear();
        self.page = 0;
        self.selected = 0;
    }

    async fn start<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        source: Source,
    ) -> Result<bool, Error<D::Error>> {
        self.first = Some(source);
        match self
            .scan(volume, Direction::Reload, None, &mut async |_| Ok(()))
            .await
        {
            Ok(()) => {
                self.active = true;
                self.selected = usize::from(!self.rows.is_empty());
                self.hint = None;
                Ok(true)
            }
            Err(Error::Device(e)) => Err(Error::Device(e)),
            Err(_) => {
                self.clear();
                Ok(false)
            }
        }
    }

    fn offset(&self) -> usize {
        self.page.saturating_mul(CACHE)
    }

    fn selected(&self) -> Option<&Row> {
        self.rows
            .get(self.selected.checked_sub(usize::from(self.page == 0))?)
    }

    // Row zero on the first page is Files at the root and .. inside an
    // artist. Neither synthetic row can alias a real artist named Files.
    pub(super) fn folder(&self) -> bool {
        self.selected().is_none_or(|row| row.sort.folder())
    }

    /// Restore the parser immediately before this recording. Reading the
    /// row again avoids keeping a 1 KiB path per row for the life of the mount.
    pub(super) async fn recording<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
    ) -> Result<Track, Error<D::Error>> {
        let mut before = self.selected().ok_or(Error::InvalidName)?.before;
        before
            .next(volume, &mut self.scratch.scan().bytes, &mut self.names)
            .await?
            .ok_or(Error::InvalidName)
    }

    pub(super) fn cancel_warm(&mut self) {
        let scan = self.scratch.scan();
        scan.prefix.clear();
        scan.resume = None;
    }

    #[cfg(any(target_os = "none", test))]
    pub(super) fn files_selected(&self) -> bool {
        self.parent.is_none() && self.selected().is_none()
    }

    // One catalog record per idle turn. Save only fully parsed rows.
    // The visible selection and its LOAD cursor never move during I/O.
    #[cfg(any(target_os = "none", test))]
    pub(super) async fn warm_artist<D: BlockDevice>(&mut self, volume: &mut Volume<D>) -> bool {
        let Some(row) = self.selected() else {
            return false;
        };
        let Details::Artist(count) = row.details else {
            return false;
        };
        let first = row.before;
        let scan = self.scratch.scan();
        let (before, ordinal) = scan.resume.unwrap_or((first, 0));
        if scan.prefix.is_full() || u32::try_from(scan.prefix.len()).expect("prefix") >= count {
            return false;
        }
        let mut next = before;
        let Ok(Some(track)) = next.next(volume, &mut scan.bytes, &mut self.names).await else {
            return false;
        };
        let ordinal = ordinal.saturating_add(1);
        let matches = self
            .selected()
            .is_some_and(|r| track.artist.eq_ignore_ascii_case(&r.sort.name));
        let scan = self.scratch.scan();
        if matches {
            let Ok(title) = track.title.as_str().try_into() else {
                return false;
            };
            let _ = scan.prefix.push(Song {
                before,
                ordinal,
                title,
                tags: Tags::new(&track.path, track.bpm, &track.key),
            });
        }
        scan.resume = Some((next, ordinal));
        !scan.prefix.is_full() && u32::try_from(scan.prefix.len()).expect("prefix") < count
    }

    /// Keep the least keys above a forward boundary or the
    /// greatest keys below a backward boundary. If a key drops out, the
    /// advancing cut cannot admit it again. Repeated folders can therefore
    /// be counted and merged in one pass with two screens in memory.
    async fn scan<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        direction: Direction,
        boundary: Option<SortKey>,
        service: &mut impl AsyncFnMut(&mut Volume<D>) -> Result<(), Error<D::Error>>,
    ) -> Result<(), Error<D::Error>> {
        let Some(mut source) = self.first else {
            return Ok(());
        };
        let scan = self.scratch.scan();
        let reverse = matches!(direction, Direction::Backward);
        self.rows.clear();
        // The root records the first occurrence and exact match count.
        // Child ordinals are relative to that same starting cursor in
        // both directions, even when multiple tracks have the same title.
        let mut remaining = u32::MAX;
        let mut ordinal = 0_u32;
        if let Some(parent) = &self.parent {
            source = parent.before;
            remaining = parent.songs;
            if let Some((next, seen)) = scan.resume.take() {
                source = next;
                ordinal = seen;
                for song in &scan.prefix {
                    let sort = SortKey {
                        name: song.title.as_str().try_into().expect("short title"),
                        ordinal: song.ordinal,
                    };
                    let at = self.rows.partition_point(|r| r.sort.order(&sort).is_lt());
                    let _ = self.rows.insert(
                        at,
                        Row {
                            sort,
                            before: song.before,
                            details: Details::Track(song.tags.clone()),
                        },
                    );
                    remaining = remaining.saturating_sub(1);
                }
                scan.prefix.clear();
            }
        }
        self.more = reverse;
        let limit = CACHE.saturating_sub(usize::from(self.page == 0));
        // A Device Library lookup can fetch a separate artist page.
        // Snapshot rows share sectors and need fewer handoffs.
        let batch = if matches!(source, Source::Device(_)) {
            1
        } else {
            8
        };
        while remaining != 0 {
            if ordinal != 0 && ordinal.is_multiple_of(batch) {
                service(volume).await?;
                #[cfg(target_os = "none")]
                embassy_futures::yield_now().await;
            }
            let before = source;
            let Some(track) = source
                .next(volume, &mut scan.bytes, &mut self.names)
                .await?
            else {
                break;
            };
            ordinal = ordinal.checked_add(1).ok_or(Error::InvalidName)?;
            // Group by the exported artist before shortening the display
            // name. At the root, uncredited songs follow the artist folders.
            let folder = if let Some(parent) = &self.parent {
                if !track.artist.eq_ignore_ascii_case(&parent.artist) {
                    continue;
                }
                remaining = remaining.saturating_sub(1);
                false
            } else {
                !track.artist.is_empty()
            };
            let sort = if folder {
                SortKey {
                    name: track.artist,
                    ordinal: 0,
                }
            } else {
                SortKey {
                    name: track.title,
                    ordinal,
                }
            };
            if let Some(edge) = &boundary {
                let order = sort.order(edge);
                let include = match direction {
                    Direction::Reload => !order.is_lt(),
                    Direction::Forward => order.is_gt(),
                    Direction::Backward => order.is_lt(),
                };
                if !include {
                    continue;
                }
            }

            let mut at = match self.rows.binary_search_by(|row| row.sort.order(&sort)) {
                Ok(i) => {
                    if let Details::Artist(count) = &mut self.rows[i].details {
                        *count = count.saturating_add(1);
                    }
                    continue;
                }
                Err(i) => i,
            };
            if self.rows.len() == limit {
                self.more = true;
                if reverse {
                    if at == 0 {
                        continue;
                    }
                    self.rows.remove(0);
                    at = at.saturating_sub(1);
                } else {
                    if at == limit {
                        continue;
                    }
                    self.rows.pop();
                }
            }
            let details = if folder {
                Details::Artist(1)
            } else {
                Details::Track(Tags::new(&track.path, track.bpm, &track.key))
            };
            let _ = self.rows.insert(
                at,
                Row {
                    sort,
                    before,
                    details,
                },
            );
        }
        Ok(())
    }

    /// Turn within a page without I/O. Store the parent's first sort key
    /// so returning from an artist takes one scan even on a distant page.
    pub(super) async fn navigate<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        command: Command,
        service: &mut impl AsyncFnMut(&mut Volume<D>) -> Result<(), Error<D::Error>>,
    ) -> Result<(), Error<D::Error>> {
        if matches!(command, Command::Turn(_) | Command::Page(_) | Command::Back) {
            self.cancel_warm();
        }
        if let Command::Turn(delta) | Command::Page(delta) = command {
            let target = self
                .offset()
                .saturating_add(self.selected)
                .saturating_add_signed(isize::from(delta));
            while target < self.offset() {
                let edge = self.rows.first().map(|row| row.sort.clone());
                self.page = self.page.saturating_sub(1);
                self.scan(volume, Direction::Backward, edge, service)
                    .await?;
            }
            while self.more && target >= self.offset().saturating_add(CACHE) {
                let edge = self.rows.last().map(|row| row.sort.clone());
                self.page = self.page.saturating_add(1);
                self.scan(volume, Direction::Forward, edge, service).await?;
            }
            let len = self.rows.len().saturating_add(usize::from(self.page == 0));
            self.selected = target
                .saturating_sub(self.offset())
                .min(len.saturating_sub(1));
        } else if let Some(parent) = self.parent.take() {
            self.page = parent.page;
            self.selected = parent.selected;
            self.scan(volume, Direction::Reload, parent.first, service)
                .await?;
        } else if command == Command::Back || self.selected().is_none() {
            self.active = false;
        } else if let Some(row) = self.selected()
            && let Details::Artist(songs) = row.details
        {
            self.parent = Some(Parent {
                before: row.before,
                songs,
                artist: row.sort.name.clone(),
                first: self.rows.first().map(|row| row.sort.clone()),
                page: self.page,
                selected: self.selected,
            });
            self.page = 0;
            self.scan(volume, Direction::Reload, None, service).await?;
            self.selected = usize::from(!self.rows.is_empty());
        }
        Ok(())
    }

    pub fn view(&self, view: &mut View) {
        view.folder = label(match (&self.parent, self.first) {
            (Some(parent), _) => &parent.artist,
            (_, Some(Source::Device(_))) => "Device Library",
            _ => "OneLibrary",
        });
        // Keep sort keys and LOAD cursors here. Only six labels cross
        // into the LCD snapshot, including the synthetic first row.
        let start = if self.selected < ROWS { 0 } else { ROWS };
        let prefix = usize::from(self.page == 0);
        view.offset = self.offset().saturating_add(start);
        view.selected = self.selected.saturating_sub(start);
        view.more =
            self.more || self.rows.len().saturating_add(prefix) > start.saturating_add(ROWS);
        if self.page == 0 && start == 0 {
            if self.parent.is_some() {
                view.push("..", Icon::Folder, "");
            } else {
                view.push("Files", Icon::Drive, "");
            }
        }
        for row in self
            .rows
            .iter()
            .skip(start.saturating_sub(prefix))
            .take(ROWS.saturating_sub(view.items.len()))
        {
            match &row.details {
                Details::Artist(_) => view.push(&row.sort.name, Icon::Folder, ""),
                Details::Track(tags) => {
                    let (bpm, key) = tags.display(&self.cache);
                    view.push_track(&row.sort.name, bpm, key, &tags.extension);
                }
            }
        }
        if let Some(track) = self.selected() {
            let (bpm, key) = match &track.details {
                Details::Track(tags) => tags.display(&self.cache),
                Details::Artist(songs) => {
                    let _ = write!(
                        view.detail,
                        "{songs} track{}",
                        if *songs == 1 { "" } else { "s" }
                    );
                    return;
                }
            };
            let artist = self
                .parent
                .as_ref()
                .map_or("Unknown artist", |p| p.artist.as_str());
            let _ = view.detail.push_str(&label::<20>(artist));
            if bpm != 0 {
                let _ = write!(view.detail, "  {}.{:02}", bpm / 100, bpm % 100);
            }
            let key = key_label(key);
            if !key.is_empty() {
                let _ = write!(view.detail, "  {key}");
            }
        } else if self.parent.is_some() {
            let _ = view.detail.push_str("Return to the library");
        } else {
            let _ = view
                .detail
                .push_str(self.hint.unwrap_or("Browse folders on this drive"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Status,
        browser::{Browser, Command},
        controls::Controls,
        session::Session,
    };
    use fm1_controls::Button;
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};
    use wavegraph_controller::Deck;

    fn disk(snapshot: &[u8]) -> RamCard {
        let mut disk = fat32_image(
            true,
            &[
                FileSpec {
                    short: "TRACKS~1JSO",
                    long: true,
                    name: "tracks.json",
                    data: snapshot,
                },
                FileSpec {
                    short: "FILES      ",
                    long: true,
                    name: "Files",
                    data: &[0; 512],
                },
                FileSpec {
                    short: "TUNE    MP3",
                    long: false,
                    name: "",
                    data: b"ID3 recording",
                },
            ],
        );
        let entry = disk
            .as_chunks_mut::<32>()
            .0
            .iter_mut()
            .find(|e| &e[..11] == b"FILES      ")
            .expect("Files entry");
        entry[11] = 0x10;
        entry[28..].fill(0);
        RamCard::new(disk)
    }

    #[test]
    fn sel_and_load_return_only_the_originating_picker_to_the_decks() {
        async fn execute(
            browser: &mut Browser<'_>,
            volume: &mut Volume<RamCard>,
            c: &mut Controls,
        ) {
            let cmd = c.browser.pop().expect("queued gesture");
            browser
                .act(volume, cmd, |load| load.apply(c))
                .await
                .expect("browser command");
        }

        embassy_futures::block_on(async {
            let data = br#"{"version":1,"tracks":[{"id":1,"path":"TUNE.MP3","title":"Echo"},{"id":2,"path":"missing.wav","title":"Lost"}],"playlists":[]}"#;
            let mut volume = Volume::mount(disk(data)).await.expect("FAT32");
            let mut catalog = Catalog::new();
            let mut browser = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("browser");
            let mut c = Controls::new();
            let mut s = Session::mix_ultra();
            let mut send = |c: &mut Controls, packet| s.receive(c, Status::default(), packet, 1);
            let browse = [9, 0x90, 0, 127];
            let load_a = [9, 0x91, 13, 127];
            let load_b = [9, 0x92, 13, 127];

            // A slow panel load may finish after HOME and a fresh SEL.
            // It still assigns A but must leave the new picker alone.
            let sel = |c: &mut Controls| c.apply(|b| b == Button::Sel, |_| false, |_| 0);
            sel(&mut c);
            sel(&mut c);
            c.apply(|b| b == Button::Home, |_| false, |_| 0);
            sel(&mut c);
            execute(&mut browser, &mut volume, &mut c).await;
            assert!(c.browser.open && c.decks[0].usb);
            sel(&mut c);
            execute(&mut browser, &mut volume, &mut c).await;
            assert!(!c.browser.open);

            // Loading an empty deck while stopped selects that deck.
            // A press on the decks only opens the picker.
            let mut c = Controls::new();
            for (i, button) in [load_a, load_b].into_iter().enumerate() {
                send(&mut c, button);
                assert!(c.browser.open);
                assert_eq!(c.browser.pop(), None);
                send(&mut c, button);
                assert!(c.browser.open);
                execute(&mut browser, &mut volume, &mut c).await;
                assert!(!c.browser.open);
                assert!(c.decks[i].usb);
                assert_eq!(c.focus, i);
            }

            // PLAY racing with the probe must win. A later LOAD still
            // completes if HOME and a fresh browse arrive before USB.
            send(&mut c, browse);
            send(&mut c, load_a);
            c.decks[0].playing = true;
            execute(&mut browser, &mut volume, &mut c).await;
            assert!(c.browser.open);
            assert_eq!(browser.view().notice, Some("A PLAYING"));
            c.decks[0].playing = false;
            let cue = c.decks[0].cue;
            send(&mut c, load_a);
            c.apply(|b| b == Button::Home, |_| false, |_| 0);
            send(&mut c, browse);
            execute(&mut browser, &mut volume, &mut c).await;
            assert!(c.browser.open);
            assert_ne!(c.decks[0].cue, cue);

            // A missing file and a folder both keep navigation live.
            send(&mut c, [11, 0xb0, 1, 1]);
            execute(&mut browser, &mut volume, &mut c).await;
            sel(&mut c);
            execute(&mut browser, &mut volume, &mut c).await;
            assert_eq!(browser.view().notice, Some("Track missing - check export"));
            assert!(c.browser.open);
            send(&mut c, [11, 0xb0, 1, 126]);
            execute(&mut browser, &mut volume, &mut c).await;
            sel(&mut c);
            execute(&mut browser, &mut volume, &mut c).await;
            assert_eq!(browser.view().folder, "Files");
            assert!(c.browser.open);
        });
    }

    #[test]
    fn cached_hints_fill_only_missing_fields_on_warm_and_scanned_rows() {
        embassy_futures::block_on(async {
            let data = concat!(
                r#"{"version":1,"tracks":["#,
                r#"{"path":"TUNE.MP3","title":"Echo","artist":"Unit","bpm_centi":12850},"#,
                r#"{"path":"/Second.wav","title":"Room","artist":"Unit","key_name":"Fm"}"#,
                r#"],"playlists":[]}"#,
            );
            let mut volume = Volume::mount(disk(data.as_bytes())).await.expect("FAT32");
            let mut catalog = Catalog::new();
            let echo = Cache::id("/TUNE.MP3");
            catalog.cache.remember(echo, 13, 13_000, "Am");
            let mut browser = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("mount");
            assert_eq!(browser.view().detail, "2 tracks");
            browser.catalog.warm_artist(&mut volume).await;
            assert_eq!(browser.catalog.scratch.scan().prefix.len(), 1);
            browser
                .act(&mut volume, Command::Select, |_| false)
                .await
                .expect("open Unit");
            let page = browser.view();
            assert_eq!(page.items[1].title, "Echo [129BPM, 8A, MP3]");
            assert_eq!(page.detail, "Unit  128.50  8A");
            assert_eq!(page.items[2].title, "Room [4A, WAV]");

            // A later analysis updates the retained page without a rescan.
            let cache = &mut browser.catalog.cache;
            let second = Cache::id("/Second.wav");
            cache.remember(second, 42, 12_175, "Bbm");
            assert_eq!(browser.view().items[2].title, "Room [122BPM, 4A, WAV]");
            // Reusing the pages for a rejected LOAD cannot disturb the
            // selected row or the drive-scoped cache on the next scan.
            let _ = browser.catalog.scratch.trial();
            assert_eq!(browser.view().items[2].title, "Room [122BPM, 4A, WAV]");
            let source = browser
                .catalog
                .recording(&mut volume)
                .await
                .expect("source");
            assert_eq!(source.bpm, 12_850);
            assert!(source.key.is_empty());
        });
    }

    #[test]
    fn click_then_load_then_close_survives_the_usb_queue() {
        embassy_futures::block_on(async {
            let data = br#"{"version":1,"tracks":[{"id":1,"path":"TUNE.MP3","title":"Echo","artist":"Unit","album":"","bpm_centi":12850,"key_name":"Cm","analysis_path":null},{"id":2,"path":"missing.wav","title":"Lost","artist":"Unit"},{"id":3,"path":"../TUNE.MP3","title":"Wrong path","artist":"Unit"}],"playlists":[]}"#;
            let mut volume = Volume::mount(disk(data)).await.expect("FAT32");
            let mut catalog = Catalog::new();
            let mut browser = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("browser");
            let page = browser.view();
            assert_eq!(page.folder, "OneLibrary");
            assert_eq!(page.selected, 1);
            assert_eq!(page.items[page.selected].title, "Unit");
            assert_eq!(page.items[page.selected].icon, Icon::Folder);
            assert_eq!(page.detail, "3 tracks");

            // All three Note Ons can arrive in one BLE poll before the
            // storage task wakes. Closing the view must not drop LOAD 2.
            let mut c = Controls::new();
            let mut s = Session::mix_ultra();
            c.apply(|b| b == Button::Sel, |_| false, |_| 0);
            for [status, key] in [[0x90, 0], [0x91, 13], [0x92, 13]] {
                for value in [127, 0] {
                    s.receive(&mut c, Status::default(), [9, status, key, value], 1);
                }
            }
            c.apply(|b| b == Button::Home, |_| false, |_| 0);
            assert!(!c.browser.open);
            let mut status = Status::default();
            s.publish(&mut status);
            assert_eq!(
                status.midi,
                [[0x92, 13, 127], [0x91, 13, 127], [0x90, 0, 127]]
            );
            let select = c.browser.pop().expect("encoder click");
            browser
                .act(&mut volume, select, |_| true)
                .await
                .expect("browser command");
            assert!(browser.loaded.iter().all(Option::is_none));
            let page = browser.view();
            assert_eq!(page.folder, "Unit");
            assert_eq!(page.items[page.selected].title, "Echo [129BPM, 5A, MP3]");
            assert_eq!(page.detail, "Unit  128.50  5A");
            while let Some(cmd) = c.browser.pop() {
                browser
                    .act(&mut volume, cmd, |load| load.apply(&mut c))
                    .await
                    .expect("browser command");
            }
            assert!(c.decks.iter().all(|d| d.usb && !d.playing));
            let loaded = browser.view().loaded;
            assert!(loaded.iter().flatten().all(|track| track.title == "Echo"));
            assert!(
                loaded
                    .iter()
                    .flatten()
                    .all(|track| track.key == Key::from_label("Cm"))
            );
            for note in ["Track missing - check export", "Invalid recording path"] {
                browser
                    .act(&mut volume, Command::Turn(1), |_| true)
                    .await
                    .expect("browser command");
                browser
                    .act(&mut volume, Command::choose(Deck::B, 0), |_| true)
                    .await
                    .expect("browser command");
                assert_eq!(browser.view().notice, Some(note));
                assert_eq!(browser.view().loaded, loaded);
            }
        });
    }

    #[test]
    fn artists_merge_before_pagination_and_parent_restores_the_selected_folder() {
        embassy_futures::block_on(async {
            let mut rows = Vec::new();
            for (artist, title, path) in [
                ("Zulu", "gamma", "track3.wav"),
                ("Fox", "alpha", "F.wav"),
                ("  ZULU ", "Beta", "track2.wav"),
                ("", "No Credit", "U.wav"),
                ("delta", "D", "D.wav"),
                ("UnknownArtist", "Another", "V.wav"),
                ("Echo", "E", "E.wav"),
                ("Charlie", "C", "C.wav"),
                ("alpha", "A", "A.wav"),
                ("bravo", "B", "B.wav"),
                ("zulu", "ALPHA", "TUNE.MP3"),
            ] {
                rows.push(format!(
                    r#"{{"path":"{path}","title":"{title}","artist":"{artist}"}}"#
                ));
            }
            let data = format!(
                r#"{{"version":1,"tracks":[{}],"playlists":[]}}"#,
                rows.join(",")
            );
            let mut volume = Volume::mount(disk(data.as_bytes())).await.expect("mount");
            let mut catalog = Catalog::new();
            let mut browser = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("library");
            let titles = |page: &View| {
                page.items
                    .iter()
                    .map(|r| r.title.to_string())
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                titles(&browser.view()),
                ["Files", "alpha", "bravo", "Charlie", "delta", "Echo"]
            );
            // Crossing the first LCD boundary needs no filesystem scan.
            let mut refills = 0;
            browser
                .act_with(
                    &mut volume,
                    Command::Page(6),
                    &mut refills,
                    |_, _| false,
                    &mut async |count: &mut u32, _, check| {
                        assert!(check.is_none());
                        *count = count.saturating_add(1);
                        Ok(None)
                    },
                )
                .await
                .expect("turn to second page");
            assert_eq!(refills, 0, "second screen is already cached");
            let mut artist = browser.view();
            assert_eq!(
                titles(&artist),
                ["Fox", "Zulu", "Another [WAV]", "No Credit [WAV]"]
            );
            assert_eq!(artist.selected, 1);
            assert_eq!(artist.detail, "3 tracks");
            assert!(!artist.more);
            assert_eq!(artist.items[2].icon, Icon::Track);

            for parent in [Command::Back, Command::Select] {
                if parent == Command::Select {
                    for _ in 0..32 {
                        if !browser.catalog.warm_artist(&mut volume).await {
                            break;
                        }
                    }
                    assert_eq!(browser.catalog.scratch.scan().prefix.len(), 3);
                    assert_eq!(browser.view(), artist);
                }
                // A playing deck still permits opening folders with SEL.
                browser
                    .act(&mut volume, Command::Playing(Deck::A), |_| false)
                    .await
                    .expect("artist");
                let tracks = browser.view();
                assert_eq!(tracks.location, artist.location.wrapping_add(1));
                assert_eq!(tracks.folder, "Zulu");
                assert_eq!(
                    titles(&tracks),
                    ["..", "ALPHA [MP3]", "Beta [WAV]", "gamma [WAV]"]
                );
                assert_eq!(tracks.selected, 1);
                assert_eq!(
                    browser
                        .catalog
                        .recording(&mut volume)
                        .await
                        .expect("source")
                        .path,
                    "TUNE.MP3"
                );
                if parent == Command::Select {
                    browser
                        .act(&mut volume, Command::Turn(-1), |_| false)
                        .await
                        .expect("up");
                }
                browser
                    .act(&mut volume, parent, |_| false)
                    .await
                    .expect("parent");
                // The parent restores every row and the selection. Its new
                // location tells the LCD to discard the child's scroll state.
                artist.location = tracks.location.wrapping_add(1);
                assert_eq!(browser.view(), artist);
            }
        });
    }

    #[test]
    fn same_title_different_paths_across_artist_pages_stay_loadable() {
        embassy_futures::block_on(async {
            let rows = (0..14)
                .map(|i| format!(r#"{{"path":"{i}.wav","title":"Identical","artist":"Files"}}"#))
                .collect::<Vec<_>>();
            let data = format!(
                r#"{{"version":1,"tracks":[{}],"playlists":[]}}"#,
                rows.join(",")
            );
            let mut volume = Volume::mount(disk(data.as_bytes())).await.expect("mount");
            let mut catalog = Catalog::new();
            let mut browser = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("library");
            let root = browser.view();
            assert_eq!(root.items.len(), 2);
            assert_eq!(root.items[0].icon, Icon::Drive);
            assert_eq!(root.items[1].icon, Icon::Folder);
            assert_eq!(root.detail, "14 tracks");
            for _ in 0..5 {
                browser.catalog.warm_artist(&mut volume).await;
            }
            assert_eq!(browser.catalog.scratch.scan().prefix.len(), 5);
            assert_eq!(browser.view(), root);
            browser
                .act(&mut volume, Command::Select, |_| false)
                .await
                .expect("artist");
            assert_eq!(browser.view().items[0].icon, Icon::Folder);
            for (index, delta) in [(0, 0), (5, 5), (13, 127), (10, -3), (0, -10)] {
                browser
                    .act(&mut volume, Command::Turn(delta), |_| false)
                    .await
                    .expect("turn");
                let track = browser
                    .catalog
                    .recording(&mut volume)
                    .await
                    .expect("source");
                assert_eq!(track.path.as_str(), format!("{index}.wav"));
            }
        });
    }

    #[test]
    fn picker_keeps_the_title_and_joins_only_available_fields() {
        let mut page = View::default();
        let name = "Feeling of the Raindrop (Original Mix)";
        page.push_track(name, 12_700, Key::from_label("Fm"), "flac");
        assert_eq!(
            page.line,
            "Feeling of the Raindrop (Original Mix) [127BPM, 4A, FLAC]"
        );
        assert_eq!(page.items[0].title, &page.line[..40]);
        page.push_track("B", 12_949, None, "wav");
        page.push_track("C", 0, Key::from_label(" F#m "), "mp3");
        page.push_track("D", u32::MAX, Key::from_label(" "), "");
        page.push_track("E", 0, Key::from_label("10B"), "");
        page.push_track("F", 0, Key::from_label("1m"), "AIFF");
        assert_eq!(page.items[1].title, "B [129BPM, WAV]");
        assert_eq!(page.items[2].title, "C [11A, MP3]");
        assert_eq!(page.items[3].title, "D");
        assert_eq!(page.items[4].title, "E [10B]");
        assert_eq!(page.items[5].title, "F [8A, AIFF]");

        let mut max = View::default();
        max.push_track(
            &title(&"é".repeat(255)),
            99_999,
            Key::from_label("12A"),
            "flac",
        );
        assert_eq!(max.line.len(), max.line.capacity());
        assert!(max.line.ends_with(" [1000BPM, 12A, FLAC]"));
    }

    #[test]
    fn lcd_ellipses_and_unknown_glyphs_are_never_group_keys() {
        let a = "1234567890123456α1234567890123456";
        let b = "1234567890123456β1234567890123456";
        assert_eq!(label::<31>(a), label::<31>(b));
        assert_ne!(artist(a), artist(b));
        assert!(artist(&"X".repeat(256)).is_empty());
    }

    #[test]
    fn native_only_drive_offers_files_and_explains_the_missing_snapshot() {
        embassy_futures::block_on(async {
            // Make nested directory entries using the long names and
            // cluster chains from the FAT32 test image builder. The first
            // two file clusters become PIONEER and rekordbox respectively.
            let mut disk = fat32_image(
                false,
                &[
                    FileSpec {
                        short: "PIONEER    ",
                        name: "",
                        long: false,
                        data: &[0; 512],
                    },
                    FileSpec {
                        short: "REKORD~1   ",
                        name: "rekordbox",
                        long: true,
                        data: &[0; 512],
                    },
                    FileSpec {
                        short: "EXPORT~1DB ",
                        name: "exportLibrary.db",
                        long: true,
                        data: b"database",
                    },
                ],
            );
            let records = disk.as_chunks_mut::<32>().0;
            let root = records
                .iter()
                .position(|e| &e[..11] == b"PIONEER    ")
                .expect("export root");
            let dir = &mut records[root..];
            for index in [0, 2] {
                dir[index][11] = 0x10;
                dir[index][28..].fill(0);
            }
            dir.copy_within(1..3, 16);
            dir.copy_within(3..6, 32);
            dir[1..6].fill([0; 32]);
            let mut volume = Volume::mount(RamCard::new(disk)).await.expect("FAT32");
            let mut catalog = Catalog::new();
            let mut browser = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("browser");
            assert_eq!(browser.view().folder, "OneLibrary");
            assert_eq!(browser.view().detail, "OneLibrary needs tracks.json");
            browser
                .act(&mut volume, Command::Select, |_| true)
                .await
                .expect("browser command");
            assert_eq!(browser.view().items[0].title, "..");
            assert_eq!(browser.view().items[1].title, "PIONEER");
            browser
                .act(&mut volume, Command::Select, |_| true)
                .await
                .expect("browser command");
            assert_eq!(browser.view().items[0].title, "Files");
        });
    }

    #[test]
    fn virtual_files_does_not_mask_a_folder_and_both_directions_page_correctly() {
        embassy_futures::block_on(async {
            let rows = (1..=96)
                .rev()
                .map(|i| format!(r#"{{"id":{i},"path":"TUNE.MP3","title":"Track {i:02}"}}"#))
                .collect::<Vec<_>>();
            let data = format!(
                r#"{{"version":1,"tracks":[{}],"playlists":[]}}"#,
                rows.join(",")
            );
            let mut volume = Volume::mount(disk(data.as_bytes())).await.expect("FAT32");
            let mut catalog = Catalog::new();
            let mut browser = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("browser");
            browser
                .act(&mut volume, Command::Turn(127), |_| true)
                .await
                .expect("browser command");
            for n in (1..=96).rev() {
                let view = browser.view();
                assert_eq!(
                    view.items[view.selected].title.as_str(),
                    format!("Track {n:02} [MP3]")
                );
                browser
                    .act(&mut volume, Command::Turn(-1), |_| true)
                    .await
                    .expect("browser command");
            }
            assert_eq!(browser.view().items[0].title, "Files");
            assert!(browser.catalog.files_selected());
            let before = browser.view();
            assert!(browser.list.warm(&mut volume, true).await);
            let _ = browser.list.warm(&mut volume, true).await;
            assert_eq!(browser.view(), before);
            browser
                .act(&mut volume, Command::Select, |_| true)
                .await
                .expect("browser command");
            assert_eq!(browser.view().items[0].title, "..");
            assert_eq!(browser.view().items[1].title, "Files");
            assert_eq!(browser.view().items[1].icon, Icon::Folder);
            browser
                .act(&mut volume, Command::Turn(1), |_| true)
                .await
                .expect("real directory");
            browser
                .act(&mut volume, Command::Select, |_| true)
                .await
                .expect("browser command");
            assert_eq!(browser.view().folder, "/Files");
            for _ in 0..2 {
                browser
                    .act(&mut volume, Command::Back, |_| true)
                    .await
                    .expect("browser command");
            }
            assert_eq!(browser.view().folder, "OneLibrary");
            let mut raw = Volume::mount(disk(b"[]")).await.expect("FAT32");
            let other = Browser::mount(&mut raw, &mut catalog)
                .await
                .expect("browser");
            assert_eq!(other.view().folder, "/");
            assert!(!other.view().more);
        });
    }
}
