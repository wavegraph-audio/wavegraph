//! Retain sorted FAT32 names and prefetch one screen. A page boundary is
//! the cursor of a real entry, so even a long UTF-8 name costs one cursor
//! per parent. Never store the whole directory or sort just one disk page.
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

// FAT's inline name holds the complete UTF-8 key. Use that bound for
// visible entries and a smaller, fallible copy for speculative entries.
const FULL: usize = core::mem::size_of::<Name>();
const SHORT: usize = 96;

pub(crate) struct Row<const N: usize = FULL> {
    name: String<N>,
    before: Directory,
    pub folder: bool,
    pub size: u64,
}

impl<const N: usize> Row<N> {
    fn resized<const M: usize>(&self) -> Option<Row<M>> {
        Some(Row {
            name: self.name.as_str().try_into().ok()?,
            before: self.before,
            folder: self.folder,
            size: self.size,
        })
    }

    fn order(&self, other: &Self) -> core::cmp::Ordering {
        // Compare full names, not LCD labels. Fold ASCII without a
        // Unicode table and use the original bytes to break ties.
        fn folded(name: &str) -> impl Iterator<Item = u8> {
            name.bytes().map(|b| b.to_ascii_lowercase())
        }
        let a = self.name.as_str();
        let b = other.name.as_str();
        other
            .folder
            .cmp(&self.folder)
            .then_with(|| folded(a).cmp(folded(b)))
            .then_with(|| a.cmp(b))
    }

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
struct Position {
    start: Directory,
    first: Option<Directory>,
    page: usize,
    row: usize,
}

impl Position {
    fn start(start: Directory) -> Self {
        Self {
            start,
            first: None,
            page: 0,
            row: 0,
        }
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Reload,
    Forward,
    Backward,
}

pub(crate) struct List {
    /// At the root, '..' returns to the virtual library if there is one.
    pub library: bool,
    pub path: Path,
    pub rows: Vec<Row, ROWS>,
    ahead: Vec<Row<SHORT>, ROWS>,
    overflow: bool,
    position: Position,
    more: bool,
    parents: Vec<Position, 24>,
}

impl List {
    pub fn root(start: Directory) -> Self {
        Self {
            path: Path::new(),
            rows: Vec::new(),
            ahead: Vec::new(),
            overflow: false,
            position: Position::start(start),
            more: false,
            library: false,
            parents: Vec::new(),
        }
    }

    pub fn selected(&self) -> usize {
        self.position.row
    }

    pub fn offset(&self) -> usize {
        self.position.page.saturating_mul(ROWS)
    }

    pub fn has_more(&self) -> bool {
        self.more
    }

    /// Preserve the complete filename even if the LCD shortened its label.
    pub fn file_path(&self) -> Option<Path> {
        let file = self.rows.get(self.selected()).filter(|row| !row.folder)?;
        let mut path = self.path.clone();
        file.append(&mut path)?;
        Some(path)
    }

    // A key discarded from the front six can only move farther down
    // during this scan. Keep the nearest six of those in the same order.
    // A name that cannot fit cancels speculation, never truncates a key.
    fn prefetch(&mut self, row: &Row) {
        if self.overflow && self.ahead.is_empty() {
            return;
        }
        let Some(candidate) = row.resized::<SHORT>() else {
            self.ahead.clear();
            self.overflow = true;
            return;
        };
        let at = self.ahead.partition_point(|r| r.order(&candidate).is_lt());
        if self.ahead.is_full() {
            self.overflow = true;
            if at == ROWS {
                return;
            }
            self.ahead.pop();
        }
        let _ = self.ahead.insert(at, candidate);
    }

    /// Select the nearest six names on the requested side of the
    /// boundary. A full forward page discards its greatest candidate.
    /// A backward page discards its least. The retained rows therefore
    /// remain sorted, regardless of the order of entries on disk.
    async fn scan<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        direction: Direction,
        service: &mut impl AsyncFnMut(&mut Volume<D>) -> Result<(), Error<D::Error>>,
    ) -> Result<(), Error<D::Error>> {
        let reverse = matches!(direction, Direction::Backward);
        let edge = match direction {
            Direction::Forward => self.rows.last().map(|row| row.before),
            Direction::Backward => self.rows.first().map(|row| row.before),
            Direction::Reload => self.position.first,
        };
        self.rows.clear();
        self.ahead.clear();
        self.overflow = false;
        let boundary = if let Some(mut before) = edge {
            Some(
                volume
                    .next_entry(&mut before)
                    .await?
                    .ok_or(Error::InvalidCluster)?,
            )
        } else {
            None
        };
        let boundary: Option<Row> = boundary.map(|entry| Row {
            before: self.position.start,
            name: entry.name.as_str().try_into().expect("inline FAT name"),
            folder: entry.is_directory,
            size: entry.size,
        });

        let parent = self.position.page == 0 && (self.library || !self.parents.is_empty());
        let limit = ROWS.saturating_sub(usize::from(parent));
        self.more = reverse;
        let mut dir = self.position.start;
        let mut count = 0_u8;
        loop {
            let before = dir;
            let Some(entry) = volume.next_entry(&mut dir).await? else {
                break;
            };
            // Hidden files and sidecars cost USB time too. Give the
            // player a turn even in a directory with no playable names.
            count = count.wrapping_add(1);
            if count & 7 == 0 {
                service(volume).await?;
                #[cfg(target_os = "none")]
                embassy_futures::yield_now().await;
            }
            if !visible(&entry) {
                continue;
            }
            let row: Row = Row {
                before,
                name: entry.name.as_str().try_into().expect("inline FAT name"),
                folder: entry.is_directory,
                size: entry.size,
            };
            if let Some(bound) = &boundary {
                let order = row.order(bound);
                let include = match direction {
                    Direction::Reload => !order.is_lt(),
                    Direction::Forward => order.is_gt(),
                    Direction::Backward => order.is_lt(),
                };
                if !include {
                    continue;
                }
            }
            let mut at = self.rows.partition_point(|r| r.order(&row).is_lt());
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
                        self.prefetch(&row);
                        continue;
                    }
                    if let Some(displaced) = self.rows.pop() {
                        self.prefetch(&displaced);
                    }
                }
            }
            let _ = self.rows.insert(at, row);
        }

        // A reload restores the first entry inclusively. Page zero
        // never needs a lower bound, even with the synthetic parent.
        self.position.first = if self.position.page == 0 {
            None
        } else {
            self.rows.first().map(|row| row.before)
        };
        if parent {
            let _ = self.rows.insert(
                0,
                Row {
                    before: self.position.start,
                    name: String::new(),
                    size: 0,
                    folder: true,
                },
            );
        }
        self.position.row = self.position.row.min(self.rows.len().saturating_sub(1));
        Ok(())
    }

    pub async fn load<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        service: &mut impl AsyncFnMut(&mut Volume<D>) -> Result<(), Error<D::Error>>,
    ) -> Result<(), Error<D::Error>> {
        self.scan(volume, Direction::Reload, service).await
    }

    pub async fn turn<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        delta: i8,
        service: &mut impl AsyncFnMut(&mut Volume<D>) -> Result<(), Error<D::Error>>,
    ) -> Result<(), Error<D::Error>> {
        let target = self
            .offset()
            .saturating_add(self.selected())
            .saturating_add_signed(isize::from(delta));
        while target < self.offset() {
            self.position.page = self.position.page.saturating_sub(1);
            self.scan(volume, Direction::Backward, service).await?;
        }
        while self.more && target >= self.offset().saturating_add(ROWS) {
            self.position.page = self.position.page.saturating_add(1);
            if self.ahead.is_empty() {
                self.scan(volume, Direction::Forward, service).await?;
            } else {
                self.rows.clear();
                for row in &self.ahead {
                    let _ = self.rows.push(row.resized::<FULL>().expect("cached name"));
                }
                self.ahead.clear();
                self.position.first = self.rows.first().map(|row| row.before);
                self.more = self.overflow;
            }
        }
        self.position.row = target
            .saturating_sub(self.offset())
            .min(self.rows.len().saturating_sub(1));
        Ok(())
    }

    pub async fn enter<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        service: &mut impl AsyncFnMut(&mut Volume<D>) -> Result<(), Error<D::Error>>,
    ) -> Result<(), Error<D::Error>> {
        let Some(row) = self.rows.get(self.selected()).filter(|row| row.folder) else {
            return Ok(());
        };
        if row.name.is_empty() {
            return self.back(volume, service).await;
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
        self.load(volume, service).await
    }

    pub async fn back<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        service: &mut impl AsyncFnMut(&mut Volume<D>) -> Result<(), Error<D::Error>>,
    ) -> Result<(), Error<D::Error>> {
        if let Some(parent) = self.parents.pop() {
            self.path.truncate(self.path.rfind('/').unwrap_or(0));
            self.position = parent;
            self.load(volume, service).await?;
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
        list.load(&mut volume, &mut async |_| Ok(()))
            .await
            .expect("root");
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
                list.turn(&mut volume, i8::MAX, &mut async |_| Ok(()))
                    .await
                    .expect("past end");
                assert_eq!(list.selected(), count.saturating_sub(1));
                assert_eq!(list.file_path().is_none(), count == 0);
                list.turn(&mut volume, i8::MIN, &mut async |_| Ok(()))
                    .await
                    .expect("past start");
                assert_eq!(list.selected(), 0);
            }
        });
    }

    #[test]
    fn mixed_case_compares_full_names_across_pages() {
        run(async {
            let mut entries: Vec<_, 7> = tracks().into_iter().rev().collect();
            entries.extend([FileSpec {
                short: "AFTER   FLA",
                name: "after.flac",
                long: true,
                data: b"fLaC",
            }]);
            let (mut volume, mut list) = browse(RamCard::new(fat32_image(false, &entries))).await;
            assert_eq!(list.rows[0].label(), "A.MP3");
            assert_eq!(list.rows[1].label(), "after.flac");
            assert_eq!(list.ahead.len(), 1);
            list.turn(&mut volume, 6, &mut async |_| Ok(()))
                .await
                .expect("last");
            assert_eq!(list.rows[0].label(), "F.AAC");
            list.turn(&mut volume, -5, &mut async |_| Ok(()))
                .await
                .expect("back");
            assert_eq!(list.file_path().as_deref(), Some("/after.flac"));
        });
    }

    #[test]
    fn selected_path_opens_the_original_utf8_filename() {
        run(async {
            const TRACK: &str = "zéro after midnight (Original Club Mix).FlAc";
            let mut entries: Vec<_, 7> = tracks().into_iter().collect();
            entries.extend([FileSpec {
                short: "ZEROAF~1FLA",
                name: TRACK,
                long: true,
                data: b"fLaC",
            }]);
            let (mut volume, mut list) = browse(RamCard::new(fat32_image(true, &entries))).await;
            assert!(list.has_more());
            list.turn(&mut volume, 8, &mut async |_| Ok(()))
                .await
                .expect("next page");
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
                let index = 119_usize.saturating_sub(index);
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
            assert_eq!(list.rows[0].label(), "MUSIC");
            list.enter(&mut volume, &mut async |_| Ok(()))
                .await
                .expect("open folder");
            assert_eq!(list.path, "/MUSIC");
            assert_eq!(list.rows[0].label(), "..");
            assert!(list.file_path().is_none());

            let mut refills = 0_usize;
            list.turn(&mut volume, i8::MAX, &mut async |_| {
                refills = refills.saturating_add(1);
                Ok(())
            })
            .await
            .expect("last file");
            assert!(refills > 0);
            for index in (0..120).rev() {
                let path = list.file_path().expect("song");
                assert_eq!(path.as_str(), format!("/MUSIC/SONG{index:04}.MP3"));
                list.turn(&mut volume, -1, &mut async |_| Ok(()))
                    .await
                    .expect("rewind");
            }
            list.enter(&mut volume, &mut async |_| Ok(()))
                .await
                .expect("virtual parent");
            assert!(list.path.is_empty());
            assert_eq!(list.offset(), 0);
            assert_eq!(list.rows[list.selected()].label(), "MUSIC");
            list.turn(&mut volume, 6, &mut async |_| Ok(()))
                .await
                .expect("last file");
            assert_eq!(list.rows[list.selected()].label(), "F.AAC");
        });
    }
}
