//! Stream the track table of a legacy rekordbox `export.pdb`. This is
//! DeviceSQL, a separate catalog from OneLibrary on dual-format exports.
//! See [Database Exports], particularly Table Pages, Track Rows, and
//! DeviceSQL Strings. The field offsets follow Crate Digger's [schema].
//!
//! [Database Exports]: https://djl-analysis.deepsymmetry.org/rekordbox-export-analysis/exports.html
//! [schema]: https://github.com/Deep-Symmetry/crate-digger/blob/main/src/main/kaitai/rekordbox_pdb.ksy

use super::{catalog::Track, directory::Path, label};
use fm1_fat32::{BlockDevice, Error, File, Volume};

type Page = [u8; 4096];

/// One bookmark per browser page. The buffer belongs to the mount and can
/// hold a different database page when this bookmark is restored.
#[derive(Clone, Copy, Debug)]
pub(super) struct Cursor {
    file: File,
    after: File,
    page: u32,
    last: u32,
    remaining: u32,
    row: usize,
}

fn word(bytes: &[u8], at: usize) -> Option<usize> {
    let pair = bytes.get(at..)?.first_chunk()?;
    Some(usize::from(u16::from_le_bytes(*pair)))
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// Page zero contains 16-byte table pointers at byte 28. The linked
/// list for type zero ends at its last page even if that page has a link.
fn header(file: File, buf: &Page) -> Option<Cursor> {
    if number(buf, 0)? != 0 || number(buf, 4)? != 4096 {
        return None;
    }
    let pages = u32::try_from(file.size() >> 12).ok()?;
    let count = usize::try_from(number(buf, 8)?).ok()?;
    let entries = buf[28..].as_chunks::<16>().0.get(..count)?;
    let tracks = entries.iter().find(|t| number(&t[..], 0) == Some(0))?;
    let page = number(tracks, 8)?;
    let last = number(tracks, 12)?;
    if !(1..pages).contains(&page) || !(1..pages).contains(&last) {
        return None;
    }
    Some(Cursor {
        file,
        after: file,
        page,
        last,
        remaining: pages.saturating_sub(1),
        row: 0,
    })
}

/// A missing track table or unsupported page size leaves Files available.
/// Keep the same buffer for this mount. Clear the first four bytes after
/// borrowing it for any other purpose.
pub(super) async fn open<D: BlockDevice>(
    volume: &mut Volume<D>,
    mut file: File,
    buf: &mut Page,
) -> Result<Option<Cursor>, Error<D::Error>> {
    if file.position() != 0 {
        volume.seek(&mut file, 0).await?;
    }
    let len = volume.read_file(&mut file, buf).await?;
    let cursor = if len == buf.len() {
        header(file, buf)
    } else {
        None
    };
    buf[..4].fill(0);
    Ok(cursor)
}

impl Cursor {
    /// Read consecutive pages without seeking. The FAT driver follows
    /// the cluster chain from the beginning for every absolute seek.
    async fn read<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        buf: &mut Page,
    ) -> Result<bool, Error<D::Error>> {
        // Mark the reserved first word only after a complete read. Check
        // both the in-memory tag and the on-disk page number on a cache hit.
        const TAG: &[u8; 4] = b"PDB!";
        let start = u64::from(self.page) << 12;
        if self.page == 0 || self.remaining == 0 || start >= self.file.size() {
            return Ok(false);
        }
        if &buf[..4] == TAG
            && number(buf, 4) == Some(self.page)
            && self.after.position() == start.saturating_add(4096)
        {
            return Ok(true);
        }

        // Retain a cursor at each end. Restoring a bookmark needs only
        // one page read even near the end of a fragmented database file.
        if self.file.position() != start {
            volume.seek(&mut self.file, start).await?;
        }
        self.after = self.file;
        if volume.read_file(&mut self.after, buf).await? != buf.len()
            || number(buf, 4) != Some(self.page)
            || number(buf, 8) != Some(0)
        {
            buf[..4].fill(0);
            return Ok(false);
        }
        buf[..4].copy_from_slice(TAG);
        Ok(true)
    }

    /// Skip index pages, deleted rows, and unusable paths. Bound a single
    /// search to 32 pages without a match. Across calls, a valid chain
    /// cannot visit more pages than the file contains.
    pub(super) async fn next<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        buf: &mut Page,
    ) -> Result<Option<Track>, Error<D::Error>> {
        for _ in 0..32 {
            if !self.read(volume, buf).await? {
                break;
            }
            if buf[27] & 0x40 == 0
                && let Some(track) = next_row(buf, &mut self.row)
            {
                return Ok(Some(track));
            }
            let next = number(buf, 12).unwrap_or(0);
            if self.page == self.last || self.page == next {
                break;
            }
            self.page = next;
            self.row = 0;
            self.file = self.after;
            self.remaining = self.remaining.saturating_sub(1);
        }
        self.remaining = 0;
        Ok(None)
    }
}

/// The heap grows forward from byte 40. Its index grows back from byte
/// 4096, with one offset per slot and two masks per group of 16 slots.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The 13-bit slot count bounds index sizes. The heap end check proves all groups fit."
)]
fn next_row(page: &Page, slot: &mut usize) -> Option<Track> {
    // The low 13 bits count allocated slots, including tombstones. Never
    // dereference a tombstone even if its offset looks plausible.
    let count = word(page, 24)? & 0x1fff;
    let index = 2 * count + 4 * count.div_ceil(16);
    let heap = page.get(40..page.len().checked_sub(index)?)?;
    while *slot < count {
        let i = *slot;
        *slot += 1;

        // Each complete group occupies 16*2 + 4 = 36 bytes. Skip its
        // transaction mask, then read the presence mask and live offset.
        let mask = page.len() - 36 * (i / 16) - 4;
        let bit = i % 16;
        if word(page, mask)? & (1 << bit) != 0 {
            let start = word(page, mask - 2 * (bit + 1))?;
            if let Some(track) = heap.get(start..).and_then(track) {
                return Some(track);
            }
        }
    }
    None
}

/// Track rows have a 94-byte prefix followed by 21 row-relative offsets.
/// Track string offsets 14, 17, and 20 identify the analysis file,
/// title, and audio file in the rekordbox Device Library row.
fn track(row: &[u8]) -> Option<Track> {
    if word(row, 0)? != 0x24 {
        return None;
    }
    let mut path = Path::new();
    let mut title = text(row, 94 + 2 * 17, &mut path)
        .map(|()| label(path.trim()))
        .unwrap_or_default();
    path.clear();
    let analysis = text(row, 94 + 2 * 14, &mut path).and_then(|()| super::analysis::path(&path));
    path.clear();
    text(row, 94 + 2 * 20, &mut path)?;

    // Leave path validation to the shared catalog. Use a file stem only
    // when the library has no usable display title.
    let local = path.strip_prefix('/').unwrap_or(path.as_str());
    if title.is_empty() {
        let file = local.rsplit('/').next()?;
        title = label(file.rsplit_once('.').map_or(file, |(stem, _)| stem));
    }

    // Exported audio commonly uses Contents/Artist/Album/File. Treat the
    // artist directory as a hint to avoid a second table scan per track.
    let mut parts = local.split('/');
    let mut artist = heapless::String::new();
    if parts.next()?.eq_ignore_ascii_case("Contents")
        && let Some(name) = parts.next()
        && parts.next().is_some()
    {
        artist = label(name);
    }
    Some(Track {
        title,
        artist,
        bpm: number(row, 0x38)?,
        key: heapless::String::new(),
        path,
        analysis,
    })
}

/// DeviceSQL string lengths include the header. Short ASCII lengths use
/// the high seven bits. Long ASCII and UTF-16LE share a four-byte header.
fn text(row: &[u8], pointer: usize, out: &mut Path) -> Option<()> {
    let offset = word(row, pointer)?;
    if offset < 94 + 2 * 21 {
        return None;
    }
    let s = row.get(offset..)?;
    let tag = *s.first()?;
    let body = match tag {
        0x40 | 0x90 => s.get(4..word(s, 1)?)?,
        n if n & 1 != 0 => s.get(1..usize::from(n >> 1))?,
        _ => return None,
    };
    if tag == 0x90 {
        let (units, rest) = body.as_chunks::<2>();
        if !rest.is_empty() {
            return None;
        }
        for ch in char::decode_utf16(units.iter().copied().map(u16::from_le_bytes)) {
            out.push(ch.ok()?).ok()?;
        }
    } else {
        out.push_str(core::str::from_utf8(body).ok()?).ok()?;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::task::{Context, Poll, Waker};
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

    fn run(f: impl Future<Output = ()>) {
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(core::pin::pin!(f).poll(&mut cx), Poll::Ready(()));
    }

    async fn disk(data: &[u8]) -> (Volume<RamCard>, File) {
        let file = FileSpec {
            name: "",
            short: "EXPORT  PDB",
            long: false,
            data,
        };
        let mut volume = Volume::mount(RamCard::new(fat32_image(true, &[file])))
            .await
            .expect("mount");
        let file = volume.open_file("export.pdb").await.expect("export");
        (volume, file)
    }

    // Tracks are the second table. Its index page links to page 3, then
    // page 2. A bogus next link on the last page must never be followed.
    fn export() -> [Page; 4] {
        let mut pages = [[0; 4096]; 4];
        pages[0][4..8].copy_from_slice(&4096_u32.to_le_bytes());
        pages[0][8] = 2;
        pages[0][28] = 2;
        pages[0][52] = 1;
        pages[0][56] = 2;
        pages[1][4] = 1;
        pages[1][12] = 3;
        pages[1][27] = 0x64;
        pages[3][4] = 3;
        pages[3][12] = 2;
        pages[2][4] = 2;
        pages[2][12] = 3;

        // Slot zero is a tombstone. Slot 16 starts a second group.
        pages[3][24] = 17;
        pages[3][27] = 0x34;
        pages[3][4092] = 2;
        pages[3][4090] = 200;
        pages[3][4088] = 0;
        pages[3][4056] = 1;
        pages[3][4054] = 200;
        pages[2][24] = 1;
        pages[2][27] = 0x24;
        pages[2][4092] = 1;

        for (page, at) in [(3, 40), (3, 240), (2, 40)] {
            let row = &mut pages[page][at..];
            row[0] = 0x24;
            row[56..60].copy_from_slice(&12825_u32.to_le_bytes());
            row[128] = 136;
            row[134] = 150;
            row[136..141].copy_from_slice(b"\x0bAcid");
            row[150..156].copy_from_slice(b"\x0dA.wav");
        }
        pages[3][40 + 122] = 156;
        pages[3][196] = 69;
        pages[3][197..230].copy_from_slice(b"/PIONEER/USBANLZ/P01/ANLZ0000.DAT");
        pages[3][376..385].copy_from_slice(b"\x40\x09\0\0Shift");
        pages[2][176] = 3;
        let path = "/Contents/DJ/Album/Mixé.wav";
        let wide = &mut pages[2][190..];
        // Replace the entire short-string header and payload with a
        // UTF-16LE header, including both bytes of the byte count.
        wide[0] = 0x90;
        let size = path
            .encode_utf16()
            .count()
            .saturating_mul(2)
            .saturating_add(4);
        wide[1..3].copy_from_slice(&u16::try_from(size).expect("fixture fits").to_le_bytes());
        wide[3] = 0;
        for (pair, unit) in wide[4..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(path.encode_utf16())
        {
            *pair = unit.to_le_bytes();
        }
        pages
    }

    #[test]
    fn deleted_slots_two_groups_and_bookmark_after_buffer_reuse() {
        run(async {
            let (mut volume, file) = disk(export().as_flattened()).await;
            let mut buf = [0; 4096];
            let mut cursor = open(&mut volume, file, &mut buf)
                .await
                .expect("read")
                .expect("table");
            let first = cursor
                .next(&mut volume, &mut buf)
                .await
                .expect("read")
                .expect("first");
            assert_eq!(first.title, "Acid");
            assert_eq!(first.bpm, 12825);
            assert_eq!(
                first.analysis.as_deref(),
                Some("/PIONEER/USBANLZ/P01/ANLZ0000.DAT")
            );
            let mut saved = cursor;
            let second = cursor
                .next(&mut volume, &mut buf)
                .await
                .expect("read")
                .expect("second");
            assert_eq!(second.title, "Shift");
            let last = cursor
                .next(&mut volume, &mut buf)
                .await
                .expect("read")
                .expect("last");
            assert_eq!(last.path, "/Contents/DJ/Album/Mixé.wav");
            assert_eq!(last.artist, "DJ");
            assert_eq!(last.title, "Mix?");
            assert!(
                cursor
                    .next(&mut volume, &mut buf)
                    .await
                    .expect("read")
                    .is_none()
            );
            let again = saved
                .next(&mut volume, &mut buf)
                .await
                .expect("read")
                .expect("restored");
            assert_eq!(again.title, second.title);
        });
    }

    #[test]
    fn invalid_sizes_offsets_strings_and_links_are_bounded() {
        let mut pages = export();
        pages[3][24..26].fill(0xff);
        assert!(next_row(&pages[3], &mut 0).is_none());
        pages[2][4090..4092].fill(0xff);
        assert!(next_row(&pages[2], &mut 0).is_none());
        pages[2][4090..4092].fill(0);
        pages[2][191] = 5;
        assert!(next_row(&pages[2], &mut 0).is_none());

        run(async {
            // Two empty pages link to each other and miss the last page.
            pages[3][12] = 1;
            let mut buf = [0; 4096];
            let (mut volume, file) = disk(pages.as_flattened()).await;
            let mut cursor = open(&mut volume, file, &mut buf)
                .await
                .expect("read")
                .expect("table");
            assert!(
                cursor
                    .next(&mut volume, &mut buf)
                    .await
                    .expect("read")
                    .is_none()
            );
            assert_eq!(cursor.remaining, 0);
            pages[0][8..12].fill(0xff);
            let (mut volume, file) = disk(pages.as_flattened()).await;
            assert!(
                open(&mut volume, file, &mut buf)
                    .await
                    .expect("read")
                    .is_none()
            );
        });
    }
}
