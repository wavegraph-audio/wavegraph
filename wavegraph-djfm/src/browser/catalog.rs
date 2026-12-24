//! One library page, with Files as a virtual first row. Keep a small set
//! of restart positions, never an index proportional to the collection.
//! The USB task owns the scratch page and every file cursor on this mount.
use super::{Item, Path, ROWS, View, label, pdb, snapshot};
use core::fmt::Write as _;
use fm1_fat32::{BlockDevice, Error, File, Volume};
use heapless::String;

pub(super) struct Track {
    pub title: String<31>,
    pub artist: String<31>,
    pub bpm: u32,
    pub key: String<6>,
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
        bytes: &mut [u8; 4096],
    ) -> Result<Option<Track>, Error<D::Error>> {
        match self {
            Self::Snapshot(cursor) => cursor.next(volume, bytes).await,
            Self::Device(cursor) => cursor.next(volume, bytes).await,
        }
    }
}

#[derive(Clone, Copy)]
struct Bookmark {
    page: usize,
    source: Source,
}

/// Kept in static RAM on the board, outside the interrupt and worker
/// stacks. Paths are full UTF-8 even when display labels are truncated.
pub(crate) struct Catalog {
    bytes: [u8; 4096],
    rows: heapless::Vec<Track, ROWS>,
    first: Option<Source>,
    next: Option<Source>,
    saved: [Option<Bookmark>; 16],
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
            bytes: [0; 4096],
            rows: heapless::Vec::new(),
            first: None,
            next: None,
            saved: [None; 16],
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
        if let Some(file) = find(volume, "/tracks.json").await?
            && let Some(cursor) = snapshot::open(volume, file, &mut self.bytes).await?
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
        if let Some(file) = find(volume, "/PIONEER/rekordbox/export.pdb").await?
            && let Some(cursor) = pdb::open(volume, file, &mut self.bytes).await?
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
    // different volume or parser. No media handle is shared with audio.
    pub fn clear(&mut self) {
        self.first = None;
        self.next = None;
        self.saved.fill(None);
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
        match self.load(volume, 0, source).await {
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

    async fn load<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        page: usize,
        mut source: Source,
    ) -> Result<(), Error<D::Error>> {
        self.rows.clear();
        self.next = None;
        self.page = page;
        if page != 0 {
            // Keep the last page with each power-of-two alignment. Short
            // reverse turns stay local, long jumps can restart from page 0.
            let slot = (page.trailing_zeros() as usize).min(15);
            self.saved[slot] = Some(Bookmark { page, source });
        }
        // Only the first page reserves a row for Files. Peek past the
        // end without consuming the first track of the following page.
        let count = ROWS.saturating_sub(usize::from(page == 0));
        while self.rows.len() < count {
            let Some(track) = source.next(volume, &mut self.bytes).await? else {
                return Ok(());
            };
            let _ = self.rows.push(track);
        }
        let mut peek = source;
        if peek.next(volume, &mut self.bytes).await?.is_some() {
            self.next = Some(source);
        }
        Ok(())
    }

    fn offset(&self) -> usize {
        self.page.saturating_mul(ROWS)
    }

    pub async fn turn<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        delta: i8,
    ) -> Result<(), Error<D::Error>> {
        let Some(first) = self.first else {
            return Ok(());
        };
        let target = self
            .offset()
            .saturating_add(self.selected)
            .saturating_add_signed(isize::from(delta));
        let page = target / ROWS;
        if page < self.page {
            let mark = self
                .saved
                .iter()
                .flatten()
                .filter(|mark| mark.page <= page)
                .max_by_key(|mark| mark.page)
                .copied()
                .unwrap_or(Bookmark {
                    page: 0,
                    source: first,
                });
            self.load(volume, mark.page, mark.source).await?;
        }
        while self.page < page {
            let Some(next) = self.next else { break };
            self.load(volume, self.page.saturating_add(1), next).await?;
        }
        let len = self.rows.len().saturating_add(usize::from(self.page == 0));
        self.selected = target
            .saturating_sub(self.offset())
            .min(len.saturating_sub(1));
        Ok(())
    }

    /// The synthetic Files entry has no track and can never alias an
    /// identically named folder or recording from the stick.
    pub(super) fn selected(&self) -> Option<&Track> {
        self.rows
            .get(self.selected.checked_sub(usize::from(self.page == 0))?)
    }

    pub fn view(&self, view: &mut View) {
        view.folder = label(match self.first {
            Some(Source::Device(_)) => "Device Library",
            _ => "OneLibrary",
        });
        view.offset = self.offset();
        view.selected = self.selected;
        view.more = self.next.is_some();
        if self.page == 0 {
            let _ = view.items.push(Item {
                title: label("Files"),
                kind: label("DIR"),
                extension: String::new(),
                folder: true,
            });
        }
        for row in &self.rows {
            let mut kind = String::new();
            // The list has four cells for rounded BPM. Keep hundredths
            // for the details strip of the highlighted recording.
            if (1..100_000).contains(&row.bpm) {
                let _ = write!(kind, "{}", row.bpm.saturating_add(50) / 100);
            } else {
                let _ = kind.push_str("---");
            }
            // A filename is a hint while browsing. Let the decoder
            // identify the actual format after loading the recording.
            let mut extension = String::new();
            if let Some((_, ext)) = row.path.rsplit('/').next().and_then(|s| s.rsplit_once('.')) {
                extension = label(ext);
                extension.make_ascii_uppercase();
            }
            let _ = view.items.push(Item {
                title: row.title.clone(),
                kind,
                extension,
                folder: false,
            });
        }
        if let Some(track) = self.selected() {
            let artist =
                if track.artist.is_empty() || track.artist.eq_ignore_ascii_case("UnknownArtist") {
                    "Unknown artist"
                } else {
                    &track.artist
                };
            let _ = view.detail.push_str(&label::<20>(artist));
            if (1..100_000).contains(&track.bpm) {
                let _ = write!(view.detail, "  {}.{:02}", track.bpm / 100, track.bpm % 100);
            }
            if !track.key.is_empty() {
                let _ = write!(view.detail, "  {}", track.key);
            }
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
    fn controller_load_returns_only_the_originating_picker_to_the_decks() {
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
            let mut s = Session::default();
            let mut send = |c: &mut Controls, packet| s.receive(c, Status::default(), packet, 1);
            let browse = [9, 0x90, 0, 127];
            let load_a = [9, 0x91, 13, 127];
            let load_b = [9, 0x92, 13, 127];

            // Both buttons return to the mixer, without changing panel
            // focus. A press on the decks only opens the picker.
            for (i, button) in [load_a, load_b].into_iter().enumerate() {
                send(&mut c, button);
                assert!(c.browser.open);
                assert_eq!(c.browser.pop(), None);
                send(&mut c, button);
                assert!(c.browser.open);
                execute(&mut browser, &mut volume, &mut c).await;
                assert!(!c.browser.open);
                assert!(c.decks[i].usb);
                assert_eq!(c.focus, 0);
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
            send(&mut c, load_b);
            execute(&mut browser, &mut volume, &mut c).await;
            assert_eq!(browser.view().notice, Some("Track missing - check export"));
            assert!(c.browser.open);
            send(&mut c, [11, 0xb0, 1, 126]);
            execute(&mut browser, &mut volume, &mut c).await;
            send(&mut c, load_b);
            execute(&mut browser, &mut volume, &mut c).await;
            assert_eq!(browser.view().folder, "Files");
            assert!(c.browser.open);
        });
    }

    #[test]
    fn click_then_load_then_close_survives_the_usb_queue() {
        embassy_futures::block_on(async {
            let data = br#"{"version":1,"tracks":[{"id":1,"path":"TUNE.MP3","title":"Echo","artist":"Unit","album":"","bpm_centi":12850,"key_name":"Cm","analysis_path":null},{"id":2,"path":"missing.wav","title":"Lost"},{"id":3,"path":"../TUNE.MP3","title":"Bad"}],"playlists":[]}"#;
            let mut volume = Volume::mount(disk(data)).await.expect("FAT32");
            let mut catalog = Catalog::new();
            let mut browser = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("browser");
            let page = browser.view();
            assert_eq!(page.folder, "OneLibrary");
            assert_eq!(page.selected, 1);
            assert_eq!(page.items[page.selected].title, "Echo");
            assert_eq!(page.items[page.selected].extension, "MP3");
            assert_eq!(page.detail, "Unit  128.50  Cm");

            // All three Note Ons can arrive in one BLE poll before the
            // storage task wakes. Closing the view must not drop LOAD 2.
            let mut c = Controls::new();
            let mut s = Session::default();
            c.apply(|b| b == Button::Seq, |_| false, |_| 0);
            for [status, key] in [[0x90, 0], [0x91, 13], [0x92, 13]] {
                for value in [127, 0] {
                    s.receive(&mut c, Status::default(), [9, status, key, value], 1);
                }
            }
            c.apply(|b| b == Button::Seq, |_| false, |_| 0);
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
            while let Some(cmd) = c.browser.pop() {
                browser
                    .act(&mut volume, cmd, |load| load.apply(&mut c))
                    .await
                    .expect("browser command");
            }
            assert!(c.decks.iter().all(|d| d.usb && !d.playing));
            let loaded = browser.view().loaded;
            assert!(loaded.iter().flatten().all(|track| track.title == "Echo"));
            for note in ["Track missing - check export", "Invalid recording path"] {
                browser
                    .act(&mut volume, Command::Turn(1), |_| true)
                    .await
                    .expect("browser command");
                browser
                    .act(&mut volume, Command::choose(Deck::B, None), |_| true)
                    .await
                    .expect("browser command");
                assert_eq!(browser.view().notice, Some(note));
                assert_eq!(browser.view().loaded, loaded);
            }
        });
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
                .map(|i| format!(r#"{{"id":{i},"path":"TUNE.MP3","title":"Track {i}"}}"#))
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
                    format!("Track {n}")
                );
                browser
                    .act(&mut volume, Command::Turn(-1), |_| true)
                    .await
                    .expect("browser command");
            }
            assert_eq!(browser.view().items[0].title, "Files");
            browser
                .act(&mut volume, Command::Select, |_| true)
                .await
                .expect("browser command");
            assert_eq!(browser.view().items[0].title, "..");
            assert_eq!(browser.view().items[1].title, "Files");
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
