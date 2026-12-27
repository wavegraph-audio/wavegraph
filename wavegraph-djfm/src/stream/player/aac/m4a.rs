//! Bounded reader for an AAC-LC track in a nonfragmented ISO base media
//! file. ISO/IEC 14496-12 section 8.7 defines the sample tables. Track
//! sample indices count whole AAC access units, each producing 1024 frames.
//! Keep separate FAT cursors for sample sizes, chunk offsets, and audio.

use super::Packet;
use fm1_fat32::{BlockDevice, Error, File, Volume};

#[derive(Clone, Copy)]
struct Span {
    start: u64,
    end: u64,
}

impl Span {
    fn len(self) -> u64 {
        self.end - self.start
    }
}

fn word(data: &[u8]) -> u32 {
    u32::from_be_bytes(data.first_chunk().copied().expect("checked field"))
}

async fn at<D: BlockDevice>(
    volume: &mut Volume<D>,
    file: &mut File,
    pos: u64,
    buf: &mut [u8],
) -> Result<(), Error<D::Error>> {
    if pos != file.position() {
        // A FAT seek walks from the first file cluster even for a short
        // step near EOF. Consume headers and gaps in the current
        // sector cache. Seek across artwork or an entire media extent.
        if let Some(mut gap @ 1..=1024) = pos.checked_sub(file.position()) {
            let mut skip = [0; 64];
            while gap > 0 {
                let n = usize::try_from(gap.min(64)).expect("short gap");
                if volume.read_file(file, &mut skip[..n]).await? != n {
                    return Err(Error::TruncatedFile);
                }
                gap -= u64::try_from(n).expect("short gap");
            }
        } else {
            volume.seek(file, pos).await?;
        }
    }
    if volume.read_file(file, buf).await? != buf.len() {
        return Err(Error::TruncatedFile);
    }
    Ok(())
}

// Each lookup stays inside its immediate parent. Skip pictures, metadata,
// and sample data by offset. Bound work even on a chain of tiny boxes.
async fn find<D: BlockDevice>(
    volume: &mut Volume<D>,
    file: &mut File,
    mut span: Span,
    wanted: &[u8; 4],
) -> Result<Option<Span>, Error<D::Error>> {
    for _ in 0..128 {
        if span.len() < 8 {
            return Ok(None);
        }
        let mut h = [0; 8];
        at(volume, file, span.start, &mut h).await?;
        let matched = h[4..] == *wanted;
        let (header, size) = match word(&h) {
            0 => (8, span.len()),
            1 if span.len() >= 16 => {
                at(volume, file, span.start + 8, &mut h).await?;
                (16, u64::from_be_bytes(h))
            }
            n => (8, u64::from(n)),
        };
        if size < header || size > span.len() {
            return Ok(None);
        }
        let end = span.start + size;
        if matched {
            return Ok(Some(Span {
                start: span.start + header,
                end,
            }));
        }
        span.start = end;
    }
    Ok(None)
}

// ISO/IEC 14496-1 descriptors prefix their payload with a tag and one
// to four base-128 length digits. FFmpeg often writes all four digits.
fn descriptor(data: &[u8], tag: u8) -> Option<&[u8]> {
    if *data.first()? != tag {
        return None;
    }
    let mut n = 0_u32;
    for i in 1..=4 {
        let digit = *data.get(i)?;
        n = (n << 7) | u32::from(digit & 127);
        if digit & 128 == 0 {
            return data.get(i + 1..)?.get(..usize::try_from(n).ok()?);
        }
    }
    None
}

fn rate(data: &[u8]) -> Option<u32> {
    let es = descriptor(data.get(4..)?, 3)?;
    // Only an elementary stream without optional URL, dependency, or OCR.
    if *es.get(2)? & 0xe0 != 0 {
        return None;
    }
    let config = descriptor(es.get(3..)?, 4)?;
    if *config.first()? != 0x40 || *config.get(1)? >> 2 != 5 {
        return None;
    }
    let asc = descriptor(config.get(13..)?, 5)?;
    let spec = wavegraph_aac::audio_specific_config(asc).ok()?;
    (spec.channels == 2).then_some(spec.rate)
}

#[derive(Clone, Copy, Default)]
struct Run {
    sample: u32,
    chunk: u32,
    per_chunk: u32,
}

// Keep short sample-to-chunk tables in the space left in an MP3 slot.
// A common audio-only layout has one run and a shorter final chunk.
const RUNS: usize = 8;

pub(super) struct Track {
    media: Span,
    runs: [Run; RUNS],
    count: usize,
    offsets: File,
    offset_base: u64,
    sizes: File,
    size_base: u64,
    fixed: u32,
    total: u32,
    next: u32,
}

pub(super) struct Sizes {
    first: u32,
    bytes: [u8; 256],
}

impl Sizes {
    pub(super) const EMPTY: Self = Self {
        first: u32::MAX,
        bytes: [0; 256],
    };
}

impl Track {
    pub(super) fn remaining(&self) -> u64 {
        u64::from(self.total - self.next) * 1024
    }

    pub(super) fn restart(&mut self, frame: u32) {
        // A bookmark already carries the byte cursor after this many
        // samples. A restart at zero loads the first chunk offset again.
        self.next = (frame / 1024).min(self.total);
    }

    async fn size<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        cache: &mut Sizes,
    ) -> Result<u32, Error<D::Error>> {
        if self.fixed != 0 {
            return Ok(self.fixed);
        }
        // Fetch 64 stsz entries at a time, including a short final page.
        let first = self.next & !63;
        if first != cache.first {
            let n = usize::try_from((self.total - first).min(64)).expect("size page");
            cache.first = u32::MAX;
            at(
                volume,
                &mut self.sizes,
                self.size_base + 4 * u64::from(first),
                &mut cache.bytes[..4 * n],
            )
            .await?;
            cache.first = first;
        }
        let slot = usize::try_from(self.next - first).expect("size slot");
        Ok(word(&cache.bytes[4 * slot..]))
    }

    pub(super) async fn read<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        file: &mut File,
        packet: &mut Packet,
        cache: &mut Sizes,
    ) -> Result<Option<usize>, Error<D::Error>> {
        if self.next == self.total {
            return Ok(None);
        }
        let n = self.size(volume, cache).await?;
        let len = usize::try_from(n).map_err(|_| Error::TruncatedFile)?;
        let buf = packet
            .get_mut(..len)
            .filter(|b| !b.is_empty())
            .ok_or(Error::TruncatedFile)?;

        // stsc entries are sorted, and the first begins at sample zero.
        // At a chunk boundary use stco, otherwise continue in this chunk.
        let run = self.runs[..self.count]
            .iter()
            .rev()
            .find(|r| r.sample <= self.next)
            .ok_or(Error::TruncatedFile)?;
        let i = self.next - run.sample;
        let offset = if i.is_multiple_of(run.per_chunk) {
            let chunk = run.chunk + i / run.per_chunk;
            let mut bytes = [0; 4];
            at(
                volume,
                &mut self.offsets,
                self.offset_base + 4 * u64::from(chunk),
                &mut bytes,
            )
            .await?;
            u64::from(word(&bytes))
        } else {
            file.position()
        };
        if offset < self.media.start
            || (self.next != 0 && offset < file.position())
            || u64::from(n) > self.media.end.saturating_sub(offset)
        {
            return Err(Error::TruncatedFile);
        }
        at(volume, file, offset, buf).await?;
        self.next += 1;
        Ok(Some(len))
    }
}

fn runs(data: &[u8], chunks: u32, samples: u32) -> Option<([Run; RUNS], usize)> {
    let mut runs = [Run::default(); RUNS];
    let count = usize::try_from(word(data.get(4..8)?)).ok()?;
    if count == 0 || count > RUNS {
        return None;
    }
    let rows = data.get(8..)?.get(..12 * count)?;
    let mut sample = 0_u32;
    for (i, row) in rows.as_chunks::<12>().0.iter().enumerate() {
        // stsc counts chunks from one. Store zero-based indices and
        // derive each run's first sample from the preceding run length.
        let chunk = word(row).checked_sub(1)?;
        let per_chunk = word(&row[4..]);
        if per_chunk == 0 || word(&row[8..]) != 1 || (i == 0 && chunk != 0) {
            return None;
        }
        let end = if i + 1 == count {
            chunks
        } else {
            word(&rows[12 * (i + 1)..]).checked_sub(1)?
        };
        if end <= chunk || end > chunks {
            return None;
        }
        runs[i] = Run {
            sample,
            chunk,
            per_chunk,
        };
        sample = sample.checked_add((end - chunk).checked_mul(per_chunk)?)?;
    }
    (sample == samples).then_some((runs, count))
}

pub(super) async fn open<D: BlockDevice>(
    volume: &mut Volume<D>,
    file: &mut File,
    packet: &mut Packet,
) -> Result<Option<(u32, Track)>, Error<D::Error>> {
    let root = Span {
        start: 0,
        end: file.size(),
    };
    macro_rules! child {
        ($span:expr, $name:expr) => {
            match find(volume, file, $span, $name).await? {
                Some(span) => span,
                None => return Ok(None),
            }
        };
    }

    let media = child!(root, b"mdat");
    let mut table = root;
    for name in [b"moov", b"trak", b"mdia", b"minf", b"stbl"] {
        table = child!(table, name);
    }
    // If moov follows the audio, reaching this table can cost a walk
    // over the entire FAT chain. Reuse that cursor for sibling lookups.
    let table_start = *file;
    let desc = child!(table, b"stsd");
    if desc.len() < 44 {
        return Ok(None);
    }
    at(volume, file, desc.start, &mut packet[..44]).await?;
    // One version-zero mp4a entry, with 28 bytes of AudioSampleEntry
    // fields before the elementary stream descriptor.
    let len = u64::from(word(&packet[8..]));
    if word(&packet[4..]) != 1
        || &packet[12..16] != b"mp4a"
        || packet[24..26] != [0, 0]
        || len < 36
        || len > desc.len() - 8
    {
        return Ok(None);
    }
    let entry = Span {
        start: desc.start + 44,
        end: desc.start + 8 + len,
    };
    let es = child!(entry, b"esds");
    let n = usize::try_from(es.len()).map_err(|_| Error::TruncatedFile)?;
    let Some(buf) = packet.get_mut(..n) else {
        return Ok(None);
    };
    at(volume, file, es.start, buf).await?;
    let Some(hz) = rate(buf) else {
        return Ok(None);
    };

    *file = table_start;
    let offsets = child!(table, b"stco");
    if offsets.len() < 8 {
        return Ok(None);
    }
    at(volume, file, offsets.start, &mut packet[..8]).await?;
    let chunks = word(&packet[4..]);
    if chunks == 0 || 4 * u64::from(chunks) > offsets.len() - 8 {
        return Ok(None);
    }
    let offset_file = *file;

    *file = table_start;
    let sizes = child!(table, b"stsz");
    if sizes.len() < 12 {
        return Ok(None);
    }
    at(volume, file, sizes.start, &mut packet[..12]).await?;
    let fixed = word(&packet[4..]);
    let total = word(&packet[8..]);
    if total == 0
        || total > u32::MAX / 1024
        || (fixed == 0 && 4 * u64::from(total) > sizes.len() - 12)
    {
        return Ok(None);
    }
    let size_file = *file;

    *file = table_start;
    let map = child!(table, b"stsc");
    let max_bytes = u64::try_from(8 + 12 * RUNS).expect("bounded chunk map");
    let n = usize::try_from(map.len().min(max_bytes)).expect("bounded chunk map");
    at(volume, file, map.start, &mut packet[..n]).await?;
    let Some((runs, count)) = runs(&packet[..n], chunks, total) else {
        return Ok(None);
    };
    let track = Track {
        media,
        runs,
        count,
        offsets: offset_file,
        offset_base: offsets.start + 8,
        sizes: size_file,
        size_base: sizes.start + 12,
        fixed,
        total,
        next: 0,
    };
    Ok(Some((hz, track)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_table_and_descriptor_lengths_are_rejected() {
        assert!(descriptor(&[5, 0x80, 0x80, 0x80, 0x80, 0], 5).is_none());
        assert!(descriptor(&[5, 8, 0], 5).is_none());
        let mut map = [0; 20];
        map[7] = 1;
        map[11] = 1;
        map[15] = 3;
        map[19] = 1;
        assert!(runs(&map, 2, 6).is_some());
        assert!(runs(&map[..19], 2, 6).is_none());
        assert!(runs(&map, 2, 5).is_none());
        map[11] = 0;
        assert!(runs(&map, 2, 6).is_none());
        map[11] = 1;
        map[12..16].fill(255);
        assert!(runs(&map, 2, 6).is_none());
    }
}
