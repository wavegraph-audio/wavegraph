//! Keep one screen of names and a small index into the current FAT32 directory.
//! Cursors belong to a single mount. Drop the list with the volume on a read
//! error or drive removal, including when the same drive comes back.

use fm1_fat32::{BlockDevice, DirEntry, Directory, Error, Name, Volume};
use heapless::{String, Vec};

pub(crate) const ROWS: usize = 6;
pub(crate) type Path = String<1024>;

/// Match the desktop library's extensions without linking its decoders.
/// A matching suffix only makes the file a candidate for inspection.
fn visible(entry: &DirEntry) -> bool {
    const MUSIC: &[&str] = &[
        "mp3", "wav", "wave", "aif", "aiff", "aifc", "ogg", "oga", "flac", "m4a", "mp4", "aac",
        "adts", "alac",
    ];
    let name = entry.name.as_str();
    // Skip FAT hidden and system entries, including macOS sidecar files.
    // Never interpret a separator inside a single name as a path component.
    if entry.attributes & 0x06 != 0
        || name.is_empty()
        || name.starts_with('.')
        || name.contains(['/', '\\'])
    {
        return false;
    }
    entry.is_directory
        || name.rsplit_once('.').is_some_and(|(_, ext)| {
            MUSIC
                .iter()
                .any(|candidate| ext.eq_ignore_ascii_case(candidate))
        })
}

pub(crate) struct Row {
    name: Name,
    pub folder: bool,
    pub size: u64,
}

impl Row {
    // The filesystem omits dot entries. Reserve an empty name for our
    // own parent row, which has no corresponding path on disk.
    pub fn label(&self) -> &str {
        if self.name.is_empty() {
            ".."
        } else {
            self.name.as_str()
        }
    }

    fn append(&self, path: &mut Path) -> Option<()> {
        // Include the slash in the UTF-8 byte budget. If it won't fit,
        // leave the current folder and its selection intact.
        let name = self.name.as_str();
        if name.is_empty() || path.capacity().saturating_sub(path.len()) <= name.len() {
            return None;
        }
        path.push('/').ok()?;
        path.push_str(name).ok()
    }
}

#[derive(Clone, Copy)]
struct Page {
    number: usize,
    start: Directory,
}

#[derive(Clone, Copy)]
struct Position {
    page: Page,
    row: usize,
}

impl Position {
    fn start(start: Directory) -> Self {
        Self {
            page: Page { number: 0, start },
            row: 0,
        }
    }
}

pub(crate) struct List {
    /// At the root, '..' returns to the virtual library if there is one.
    pub library: bool,
    pub path: Path,
    pub rows: Vec<Row, ROWS>,
    position: Position,
    next: Option<Directory>,
    parents: Vec<Position, 24>,
    bookmarks: [Option<Page>; 16],
}

impl List {
    pub fn root(start: Directory) -> Self {
        Self {
            path: Path::new(),
            rows: Vec::new(),
            position: Position::start(start),
            next: None,
            library: false,
            parents: Vec::new(),
            bookmarks: [None; 16],
        }
    }

    pub fn selected(&self) -> usize {
        self.position.row
    }

    pub fn offset(&self) -> usize {
        self.position.page.number.saturating_mul(ROWS)
    }

    pub fn has_more(&self) -> bool {
        self.next.is_some()
    }

    /// Preserve the complete filename even if the LCD shortened its label.
    pub fn file_path(&self) -> Option<Path> {
        let file = self.rows.get(self.selected()).filter(|row| !row.folder)?;
        let mut path = self.path.clone();
        file.append(&mut path)?;
        Some(path)
    }

    async fn read<D: BlockDevice>(
        volume: &mut Volume<D>,
        dir: &mut Directory,
    ) -> Result<Option<Row>, Error<D::Error>> {
        while let Some(entry) = volume.next_entry(dir).await? {
            if visible(&entry) {
                return Ok(Some(Row {
                    name: entry.name,
                    size: entry.size,
                    folder: entry.is_directory,
                }));
            }
        }
        Ok(None)
    }

    fn parent_row(&self, page: Page) -> bool {
        page.number == 0 && (self.library || !self.parents.is_empty())
    }

    pub async fn load<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
    ) -> Result<(), Error<D::Error>> {
        self.rows.clear();
        self.next = None;
        let page = self.position.page;
        if self.parent_row(page) {
            let _ = self.rows.push(Row {
                name: Name::empty(),
                size: 0,
                folder: true,
            });
        }
        let mut dir = page.start;
        while !self.rows.is_full() {
            let Some(row) = Self::read(volume, &mut dir).await? else {
                break;
            };
            let _ = self.rows.push(row);
        }
        // Look past any filtered entries before promising another page.
        // Keep the cursor before the first match, so it remains selectable.
        if self.rows.is_full() {
            let mut peek = dir;
            if Self::read(volume, &mut peek).await?.is_some() {
                self.next = Some(dir);
            }
        }
        self.position.row = self.position.row.min(self.rows.len().saturating_sub(1));
        Ok(())
    }

    fn remember(&mut self, page: Page) {
        // FAT cursors advance only. Preserve the latest odd page, the
        // latest page divisible by 2 but not 4, then 4 but not 8, etc.
        // This keeps short reverse turns local while retaining landmarks
        // for longer jumps. Beyond 16 levels the coarsest slot is shared.
        let level = usize::try_from(page.number.trailing_zeros()).expect("usize bit count");
        let slot = level.min(self.bookmarks.len().saturating_sub(1));
        self.bookmarks[slot] = Some(page);
    }

    async fn rewind<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        target: usize,
    ) -> Result<(), Error<D::Error>> {
        // A child folder borrows the bookmark table. On returning to a
        // parent we can always reconstruct a missing cursor from its path.
        let mut page = match self
            .bookmarks
            .iter()
            .flatten()
            .filter(|page| page.number <= target)
            .max_by_key(|page| page.number)
        {
            Some(page) => *page,
            None => Page {
                number: 0,
                start: volume.open_dir(&self.path).await?,
            },
        };
        while page.number < target {
            self.remember(page);
            // Only real, visible entries advance the directory cursor.
            // A synthetic parent takes one of the six slots on page zero.
            for _ in usize::from(self.parent_row(page))..ROWS {
                Self::read(volume, &mut page.start)
                    .await?
                    .ok_or(Error::InvalidCluster)?;
            }
            page.number = page.number.saturating_add(1);
        }
        self.position.page = page;
        self.load(volume).await
    }

    pub async fn turn<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        delta: i8,
    ) -> Result<(), Error<D::Error>> {
        // Resolve the signed encoder change once, even when it spans
        // several pages. Moving within the page requires no USB transfer.
        let target = self
            .offset()
            .saturating_add(self.selected())
            .saturating_add_signed(isize::from(delta));
        if target < self.offset() {
            self.rewind(volume, target / ROWS).await?;
        }
        while target >= self.offset().saturating_add(ROWS) {
            let Some(start) = self.next else { break };
            let page = self.position.page;
            self.remember(page);
            self.position.page = Page {
                number: page.number.saturating_add(1),
                start,
            };
            self.load(volume).await?;
        }
        self.position.row = target
            .saturating_sub(self.offset())
            .min(self.rows.len().saturating_sub(1));
        Ok(())
    }

    pub async fn enter<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
    ) -> Result<(), Error<D::Error>> {
        let Some(row) = self.rows.get(self.selected()).filter(|row| row.folder) else {
            return Ok(());
        };
        if row.name.is_empty() {
            return self.back(volume).await;
        }
        if self.parents.is_full() {
            return Err(Error::NameTooLong);
        }
        // Commit the new position only after FAT resolves the whole path.
        let end = self.path.len();
        row.append(&mut self.path).ok_or(Error::NameTooLong)?;
        let start = match volume.open_dir(&self.path).await {
            Ok(start) => start,
            Err(err) => {
                self.path.truncate(end);
                return Err(err);
            }
        };
        let _ = self.parents.push(self.position);
        self.position = Position::start(start);
        self.bookmarks.fill(None);
        self.load(volume).await
    }

    pub async fn back<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
    ) -> Result<(), Error<D::Error>> {
        if let Some(parent) = self.parents.pop() {
            self.path.truncate(self.path.rfind('/').unwrap_or(0));
            self.position = parent;
            self.bookmarks.fill(None);
            self.load(volume).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::task::{Context, Poll, Waker};
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

    // RamCard satisfies every sector read synchronously.
    fn run(task: impl Future<Output = ()>) {
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(core::pin::pin!(task).poll(&mut cx), Poll::Ready(()));
    }

    fn tracks<'a>() -> [FileSpec<'a>; ROWS] {
        [
            "A       MP3",
            "B       WAV",
            "C       M4A",
            "D       AIF",
            "E       OGG",
            "F       AAC",
        ]
        .map(|short| FileSpec {
            short,
            name: "",
            long: false,
            data: b"mix",
        })
    }

    async fn browse(card: RamCard) -> (Volume<RamCard>, List) {
        let mut volume = Volume::mount(card).await.expect("mount");
        let mut list = List::root(volume.open_root());
        list.load(&mut volume).await.expect("root");
        (volume, list)
    }

    #[test]
    fn hidden_and_unrelated_files_never_create_an_empty_page() {
        run(async {
            for count in [0, ROWS] {
                let mut entries: Vec<_, 9> = tracks().into_iter().take(count).collect();
                entries.extend([
                    FileSpec {
                        short: "COVER   JPG",
                        name: "",
                        long: false,
                        data: &[],
                    },
                    FileSpec {
                        short: "DUST    WAV",
                        name: "._dust.wav",
                        long: true,
                        data: &[],
                    },
                    FileSpec {
                        short: "HIDDEN  MP3",
                        name: "",
                        long: false,
                        data: &[],
                    },
                ]);
                let mut image = fat32_image(false, &entries);
                let hidden = image
                    .as_chunks_mut::<32>()
                    .0
                    .iter_mut()
                    .find(|slot| &slot[..11] == b"HIDDEN  MP3")
                    .expect("hidden file");
                hidden[11] |= 0x02;
                let (mut volume, mut list) = browse(RamCard::new(image)).await;
                assert_eq!(list.rows.len(), count);
                assert!(!list.has_more());
                list.turn(&mut volume, i8::MAX).await.expect("past end");
                assert_eq!(list.selected(), count.saturating_sub(1));
                assert_eq!(list.file_path().is_none(), count == 0);
                list.turn(&mut volume, i8::MIN).await.expect("past start");
                assert_eq!(list.selected(), 0);
            }
        });
    }

    #[test]
    fn selected_path_opens_the_original_utf8_filename() {
        run(async {
            const TRACK: &str = "Café after midnight (Original Club Mix).FlAc";
            let mut entries: Vec<_, 7> = tracks().into_iter().collect();
            entries.extend([FileSpec {
                short: "CAFEAF~1FLA",
                name: TRACK,
                long: true,
                data: b"fLaC",
            }]);
            let (mut volume, mut list) = browse(RamCard::new(fat32_image(true, &entries))).await;
            assert!(list.has_more());
            list.turn(&mut volume, 8).await.expect("next page");
            assert_eq!(list.offset(), ROWS);
            assert_eq!(list.rows[0].label(), TRACK);
            assert_eq!(list.rows[0].size, 4);
            let path = list.file_path().expect("file");
            let mut file = volume.open_file(&path).await.expect("open");
            let mut data = [0; 4];
            assert_eq!(volume.read_file(&mut file, &mut data).await, Ok(4));
            assert_eq!(&data, b"fLaC");

            // The last byte in the path budget must include the separator.
            let prefix = "x".repeat(list.path.capacity().saturating_sub(TRACK.len()));
            list.path.push_str(&prefix).expect("full prefix");
            assert!(list.file_path().is_none());
            assert_eq!(list.path.as_str(), prefix);
            assert_eq!(list.rows[0].label(), TRACK);
        });
    }

    #[test]
    fn nested_pages_rewind_and_restore_the_parent_row() {
        run(async {
            // A directory uses the same cluster chain as a file. Populate
            // eight sectors of child entries before setting the directory bit.
            let mut child = [0; 8 * 512];
            for (index, slot) in child
                .as_chunks_mut::<32>()
                .0
                .iter_mut()
                .take(120)
                .enumerate()
            {
                slot[..11].copy_from_slice(format!("SONG{index:04}MP3").as_bytes());
                slot[11] = 0x20;
            }
            let mut entries: Vec<_, 7> = tracks().into_iter().collect();
            entries.extend([FileSpec {
                short: "MUSIC      ",
                name: "",
                long: false,
                data: &child,
            }]);
            let mut image = fat32_image(true, &entries);
            let folder = image
                .as_chunks_mut::<32>()
                .0
                .iter_mut()
                .find(|slot| &slot[..11] == b"MUSIC      ")
                .expect("folder");
            folder[11] = 0x10;
            folder[28..].fill(0);
            let (mut volume, mut list) = browse(RamCard::new(image)).await;
            list.turn(&mut volume, 6).await.expect("select folder");
            list.enter(&mut volume).await.expect("open folder");
            assert_eq!(list.path, "/MUSIC");
            assert_eq!(list.rows[0].label(), "..");
            assert!(list.file_path().is_none());

            list.turn(&mut volume, i8::MAX).await.expect("last file");
            for index in (0..120).rev() {
                let path = list.file_path().expect("song");
                assert_eq!(path.as_str(), format!("/MUSIC/SONG{index:04}.MP3"));
                list.turn(&mut volume, -1).await.expect("rewind");
            }
            list.enter(&mut volume).await.expect("virtual parent");
            assert!(list.path.is_empty());
            assert_eq!(list.offset(), ROWS);
            assert_eq!(list.rows[list.selected()].label(), "MUSIC");
            list.turn(&mut volume, -1)
                .await
                .expect("parent's first page");
            assert_eq!(list.rows[list.selected()].label(), "F.AAC");
        });
    }
}
