//! Stream tracks, artists, and keys from a legacy rekordbox `export.pdb`.
//! This is DeviceSQL, a separate catalog from OneLibrary on dual-format
//! exports. See [Database Exports], particularly Table Pages, Track Rows,
//! Artist Rows, Key Rows, and DeviceSQL Strings. The field offsets follow
//! Crate Digger's [schema].
//!
//! [Database Exports]: https://djl-analysis.deepsymmetry.org/rekordbox-export-analysis/exports.html
//! [schema]: https://github.com/Deep-Symmetry/crate-digger/blob/main/src/main/kaitai/rekordbox_pdb.ksy

use super::{
    catalog::{self, Name, Track},
    directory::Path,
};
use fm1_fat32::{BlockDevice, Error, File, Volume};
use heapless::{String, Vec};

type Page = [u8; 4096];
// Track and artist pages can be discarded together between lookups.
// The artist ranges and key table in Names survive a LOAD.
pub(super) type Pages = [Page; 2];

const TRACKS: u32 = 0;
const ARTISTS: u32 = 2;
const KEYS: u32 = 5;
const TAG: &[u8; 4] = b"PDB!";

/// One bookmark per browser row. The buffer belongs to the mount and can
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
/// list for each table ends at its last page even if that page has a link.
fn header(file: File, buf: &Page, kind: u32) -> Option<Cursor> {
    if number(buf, 0)? != 0 || number(buf, 4)? != 4096 {
        return None;
    }
    let pages = u32::try_from(file.size() >> 12).ok()?;
    let count = usize::try_from(number(buf, 8)?).ok()?;
    let entries = buf[28..].as_chunks::<16>().0.get(..count)?;
    let table = entries.iter().find(|t| number(&t[..], 0) == Some(kind))?;
    let page = number(table, 8)?;
    let last = number(table, 12)?;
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
    pages: &mut Pages,
    names: &mut Names,
) -> Result<Option<Cursor>, Error<D::Error>> {
    let [buf, cache] = pages;
    cache[..4].fill(0);
    names.clear();
    if file.position() != 0 {
        volume.seek(&mut file, 0).await?;
    }
    let len = volume.read_file(&mut file, buf).await?;
    let cursor = if len == buf.len() {
        header(file, buf, TRACKS)
    } else {
        None
    };
    buf[..4].fill(0);
    if cursor.is_some() {
        for kind in [KEYS, ARTISTS] {
            // A missing or malformed optional table must not hide a
            // working track table. A hardware error still ends the mount.
            if let Some(first) = header(file, buf, kind)
                && let Err(Error::Device(error)) = names.index(volume, first, kind, cache).await
            {
                return Err(Error::Device(error));
            }
        }
    }
    Ok(cursor)
}

/// Read one physical table page from a cursor positioned at its start.
/// Return a valid cache tag only after checking both page and table IDs.
async fn read_page<D: BlockDevice>(
    volume: &mut Volume<D>,
    file: &mut File,
    buf: &mut Page,
    page: u32,
    kind: u32,
) -> Result<bool, Error<D::Error>> {
    if volume.read_file(file, buf).await? != buf.len()
        || number(buf, 4) != Some(page)
        || number(buf, 8) != Some(kind)
    {
        buf[..4].fill(0);
        return Ok(false);
    }
    buf[..4].copy_from_slice(TAG);
    Ok(true)
}

impl Cursor {
    /// Read consecutive pages without seeking. The FAT driver follows
    /// the cluster chain from the beginning for every absolute seek.
    async fn read<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        buf: &mut Page,
        kind: u32,
    ) -> Result<bool, Error<D::Error>> {
        // Mark the reserved first word only after a complete read. Check
        // both the in-memory tag and the on-disk page number on a cache hit.
        let start = u64::from(self.page) << 12;
        if self.page == 0 || self.remaining == 0 || start >= self.file.size() {
            return Ok(false);
        }
        if &buf[..4] == TAG
            && number(buf, 4) == Some(self.page)
            && number(buf, 8) == Some(kind)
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
        read_page(volume, &mut self.after, buf, self.page, kind).await
    }

    /// Skip index pages, deleted rows, and unusable paths. Bound a single
    /// search to 32 pages without a match. Across calls, a valid chain
    /// cannot visit more pages than the file contains.
    pub(super) async fn next<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        pages: &mut Pages,
        names: &mut Names,
    ) -> Result<Option<Track>, Error<D::Error>> {
        let [buf, cache] = pages;
        for _ in 0..32 {
            if !self.read(volume, buf, TRACKS).await? {
                break;
            }
            while let Some(row) = next_row(buf, &mut self.row) {
                let row = bounded(buf, row);
                if word(row, 0) != Some(0x24) {
                    continue;
                }
                // The track's main artist is at byte 68. The composer,
                // original artist, and remixer are separate references.
                let id = number(row, 68).unwrap_or(0);
                let artist = names.artist(volume, id, cache).await?;
                if let Some(track) = track(row, artist, names) {
                    return Ok(Some(track));
                }
            }
            if !self.advance(buf) {
                break;
            }
        }
        self.remaining = 0;
        Ok(None)
    }

    fn advance(&mut self, buf: &Page) -> bool {
        let next = number(buf, 12).unwrap_or(0);
        if self.page == self.last || self.page == next {
            return false;
        }
        self.page = next;
        self.row = 0;
        self.file = self.after;
        self.remaining = self.remaining.saturating_sub(1);
        true
    }
}

/// A range narrows a lookup without assuming IDs follow page order.
/// Verify the exact artist ID on the candidate page before using its text.
struct Artists {
    low: u32,
    high: u32,
    // Each copied cursor includes the current FAT cluster. It belongs
    // only to this mount and is discarded before switching drives.
    anchor: File,
}

/// Retain the compact artist index and 24 major and minor keys even
/// when the browser lends its pages to the decoder during a load.
pub(super) struct Names {
    artists: Vec<Artists, 64>,
    keys: Vec<(u32, String<12>), 24>,
}

impl Names {
    pub(super) const fn new() -> Self {
        Self {
            artists: Vec::new(),
            keys: Vec::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.artists.clear();
        self.keys.clear();
    }

    /// Visit each optional table once at mount. Bound the number of
    /// pages even when the chain loops through index pages or tombstones.
    async fn index<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        mut cursor: Cursor,
        kind: u32,
        cache: &mut Page,
    ) -> Result<(), Error<D::Error>> {
        for _ in 0..=self.artists.capacity() {
            if !cursor.read(volume, cache, kind).await? {
                break;
            }
            let mut low = u32::MAX;
            let mut high = 0;
            while let Some(row) = next_row(cache, &mut cursor.row) {
                if kind == KEYS {
                    // Key rows store a pair of IDs before the name.
                    let mut key = String::new();
                    let row = bounded(cache, row);
                    if let Some(id) = number(row, 0)
                        && id != 0
                        && row.get(8..).and_then(|s| string(s, &mut key)).is_some()
                        && !key.trim().is_empty()
                    {
                        let _ = self.keys.push((id, key));
                        if self.keys.is_full() {
                            return Ok(());
                        }
                    }
                } else if matches!(word(row, 0), Some(0x60 | 0x64))
                    && let Some(id) = number(row, 4).filter(|id| *id != 0)
                {
                    low = low.min(id);
                    high = high.max(id);
                }
            }
            if high != 0 {
                let _ = self.artists.push(Artists {
                    low,
                    high,
                    anchor: cursor.file,
                });
                if self.artists.is_full() {
                    break;
                }
            }
            if !cursor.advance(cache) {
                break;
            }
        }
        Ok(())
    }

    fn key(&self, id: u32) -> String<12> {
        self.keys
            .iter()
            .find(|(key, _)| *key == id)
            .map(|(_, name)| name.clone())
            .unwrap_or_default()
    }

    async fn artist<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        id: u32,
        cache: &mut Page,
    ) -> Result<Name, Error<D::Error>> {
        // A reordered library can have overlapping ID ranges. Bound
        // extra reads per recording even for damaged or ambiguous IDs.
        for entry in self
            .artists
            .iter()
            .filter(|p| (p.low..=p.high).contains(&id))
            .take(2)
        {
            // Cursor::read retained the file at the exact page start.
            // Copy that anchor for a random read without walking the
            // FAT from the file's first cluster on a fragmented drive.
            let mut file = entry.anchor;
            let page = u32::try_from(file.position() >> 12).expect("FAT32 page");
            if number(cache, 4) != Some(page) || &cache[..4] != TAG {
                match read_page(volume, &mut file, cache, page, ARTISTS).await {
                    Err(Error::Device(e)) => return Err(Error::Device(e)),
                    Ok(true) => {}
                    _ => continue,
                }
            }
            let mut slot = 0;
            while let Some(row) = next_row(cache, &mut slot) {
                if number(row, 4) == Some(id)
                    && let Some(name) = artist_name(bounded(cache, row))
                {
                    return Ok(name);
                }
            }
        }
        Ok(Name::new())
    }
}

/// DeviceSQL uses a one-byte string offset at 9 for short artist
/// rows. The long form sets bit 2 and stores a little-endian offset
/// at 10. Neither offset may point back into the fixed fields.
fn artist_name(row: &[u8]) -> Option<Name> {
    let (offset, header) = match word(row, 0)? {
        0x60 => (usize::from(*row.get(9)?), 10),
        0x64 => (word(row, 10)?, 12),
        _ => return None,
    };
    if offset < header {
        return None;
    }
    let mut name = Name::new();
    string(row.get(offset..)?, &mut name)?;
    Some(catalog::artist(&name))
}

/// The heap grows forward from byte 40. Its index grows back from byte
/// 4096, with one offset per slot and two masks per group of 16 slots.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The 13-bit slot count bounds index sizes. The heap end check proves all groups fit."
)]
fn next_row<'a>(page: &'a Page, slot: &mut usize) -> Option<&'a [u8]> {
    if page[27] & 0x40 != 0 {
        return None;
    }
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
            if let Some(row) = heap.get(start..) {
                return Some(row);
            }
        }
    }
    None
}

/// Offsets within a row may not address another live row's name or
/// path. Slot numbers need not follow heap order. Every slice returned
/// by `next_row` ends at the same heap boundary, so a shorter slice
/// starts later. The nearest such start is the end of this row.
fn bounded<'a>(page: &Page, row: &'a [u8]) -> &'a [u8] {
    let mut end = row.len();
    let mut slot = 0;
    while let Some(other) = next_row(page, &mut slot) {
        if other.len() < row.len() {
            end = end.min(row.len().saturating_sub(other.len()));
        }
    }
    &row[..end]
}

/// Track rows have a 94-byte prefix followed by 21 row-relative offsets.
/// Track string offsets 14, 17, and 20 identify the analysis file,
/// title, and audio file in the rekordbox Device Library row.
fn track(row: &[u8], mut artist: Name, names: &Names) -> Option<Track> {
    let mut path = Path::new();
    let mut title = text(row, 94 + 2 * 17, &mut path)
        .map(|()| catalog::title(&path))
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
        title = catalog::title(file.rsplit_once('.').map_or(file, |(stem, _)| stem));
    }

    // Some exports omit artist rows. Use the directory only as a fallback.
    let mut parts = local.split('/');
    if artist.is_empty()
        && parts.next()?.eq_ignore_ascii_case("Contents")
        && let Some(name) = parts.next()
        && parts.next().is_some()
    {
        artist = catalog::artist(name);
    }
    Some(Track {
        title,
        artist,
        bpm: number(row, 0x38)?,
        key: names.key(number(row, 32)?),
        path,
        analysis,
    })
}

/// Track strings follow the complete table of 21 string offsets.
fn text(row: &[u8], pointer: usize, out: &mut Path) -> Option<()> {
    let offset = word(row, pointer)?;
    if offset < 94 + 2 * 21 {
        return None;
    }
    string(row.get(offset..)?, out)
}

/// DeviceSQL string lengths include the header. Short ASCII lengths use
/// the high seven bits. Long ASCII and UTF-16LE share a four-byte header.
fn string<const N: usize>(s: &[u8], out: &mut String<N>) -> Option<()> {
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
            let mut names = Names::new();
            let (mut volume, file) = disk(export().as_flattened()).await;
            let mut buf = [[0; 4096]; 2];
            let mut cursor = open(&mut volume, file, &mut buf, &mut names)
                .await
                .expect("read")
                .expect("table");
            let first = cursor
                .next(&mut volume, &mut buf, &mut names)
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
                .next(&mut volume, &mut buf, &mut names)
                .await
                .expect("read")
                .expect("second");
            assert_eq!(second.title, "Shift");
            let last = cursor
                .next(&mut volume, &mut buf, &mut names)
                .await
                .expect("read")
                .expect("last");
            assert_eq!(last.path, "/Contents/DJ/Album/Mixé.wav");
            assert_eq!(last.artist, "DJ");
            assert_eq!(last.title, "Mixé");
            assert!(
                cursor
                    .next(&mut volume, &mut buf, &mut names)
                    .await
                    .expect("read")
                    .is_none()
            );
            let again = saved
                .next(&mut volume, &mut buf, &mut names)
                .await
                .expect("read")
                .expect("restored");
            assert_eq!(again.title, second.title);
        });
    }

    #[test]
    fn indexed_artists_and_keys_override_path_and_survive_page_swaps() {
        let mut pages = [[0; 4096]; 7];
        pages[..4].copy_from_slice(&export());
        pages[0][8] = 3;
        // Artist pages 4 and 5, then key page 6.
        pages[0][36] = 4;
        pages[0][40] = 5;
        pages[0][60] = 5;
        pages[0][68] = 6;
        pages[0][72] = 6;
        for i in 4_u8..=6 {
            let page = &mut pages[usize::from(i)];
            page[4] = i;
            page[8] = if i == 6 { 5 } else { 2 };
            page[24] = 1;
            page[4092] = 1;
        }
        pages[4][12] = 5;
        pages[4][40] = 0x60;
        pages[4][44] = 21;
        pages[4][49] = 10;
        pages[4][50..56].copy_from_slice(b"\x0dPulse");
        pages[5][40] = 0x64;
        pages[5][44] = 7;
        pages[5][50..52].copy_from_slice(&260_u16.to_le_bytes());
        pages[5][300..310].copy_from_slice(b"\x90\x0a\0\0R\0\xe9\0a\0");
        pages[6][40] = 8;
        pages[6][44] = 8;
        pages[6][48..52].copy_from_slice(b"\x09F#m");
        pages[3][108] = 21;
        pages[3][72] = 8;
        pages[3][308] = 99;
        pages[2][108] = 7;
        run(async {
            let (mut volume, file) = disk(pages.as_flattened()).await;
            let mut names = Names::new();
            let mut buf = [[0; 4096]; 2];
            let mut cursor = open(&mut volume, file, &mut buf, &mut names)
                .await
                .expect("read")
                .expect("table");
            let first = cursor
                .next(&mut volume, &mut buf, &mut names)
                .await
                .expect("read")
                .expect("first");
            assert_eq!(first.artist, "Pulse");
            assert_eq!(first.key, "F#m");
            let missing = cursor
                .next(&mut volume, &mut buf, &mut names)
                .await
                .expect("read")
                .expect("second");
            assert!(missing.artist.is_empty());
            assert!(missing.key.is_empty());
            let mut last = cursor;
            let third = cursor
                .next(&mut volume, &mut buf, &mut names)
                .await
                .expect("read")
                .expect("third");
            assert_eq!(third.artist, "Réa");
            // A corrupt artist pointer is optional and cannot hide audio.
            buf[1][50..52].fill(0xff);
            let fallback = last
                .next(&mut volume, &mut buf, &mut names)
                .await
                .expect("read")
                .expect("fallback");
            assert_eq!(fallback.artist, "DJ");
            names.clear();
            assert!(names.artists.is_empty());
            assert!(names.key(8).is_empty());
        });
    }

    #[test]
    fn relative_name_offsets_cannot_cross_into_another_live_artist() {
        let mut page = [0; 4096];
        page[24] = 2;
        page[4092] = 3;
        // The later heap record is first in slot order.
        page[4090] = 24;
        page[64] = 0x60;
        page[73] = 10;
        page[74..80].copy_from_slice(b"\x0dPulse");
        page[40] = 0x60;
        page[49] = 34;
        let mut slot = 0;
        let first = next_row(&page, &mut slot).expect("higher offset");
        assert_eq!(artist_name(bounded(&page, first)).as_deref(), Some("Pulse"));
        let second = next_row(&page, &mut slot).expect("lower offset");
        assert!(artist_name(bounded(&page, second)).is_none());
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
        let mut names = Names::new();
        let row = next_row(&pages[2], &mut 0).expect("track row");
        assert!(track(row, Name::new(), &names).is_none());

        run(async {
            // Two empty pages link to each other and miss the last page.
            pages[3][12] = 1;
            let mut buf = [[0; 4096]; 2];
            let (mut volume, file) = disk(pages.as_flattened()).await;
            let mut cursor = open(&mut volume, file, &mut buf, &mut names)
                .await
                .expect("read")
                .expect("table");
            assert!(
                cursor
                    .next(&mut volume, &mut buf, &mut names)
                    .await
                    .expect("read")
                    .is_none()
            );
            assert_eq!(cursor.remaining, 0);
            pages[0][8..12].fill(0xff);
            let (mut volume, file) = disk(pages.as_flattened()).await;
            assert!(
                open(&mut volume, file, &mut buf, &mut names)
                    .await
                    .expect("read")
                    .is_none()
            );
        });
    }
}
