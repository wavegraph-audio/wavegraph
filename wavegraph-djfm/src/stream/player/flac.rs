//! Native FLAC on an asynchronous, forward-only FAT cursor. Read one
//! sector at a time and lend complete frames to the decoder. Each deck
//! keeps bounded lookahead for sync words spanning two sectors.

use super::{BLOCK, Format, LIMIT, Outcome, Packet, Planes};
use fm1_fat32::{BlockDevice, Error, File, Volume};
use wavegraph_flac::{Crc16Ansi, FlacFrameDecoder, FlacStreamInfo};

const SECTOR: usize = 512;

/// Keep tiny leading frames out of the two LOAD timing windows. Constant
/// stereo subframes can encode thousands of samples in a few bytes, so
/// timing them alone misses both USB reads and normal decoding work.
#[derive(Default)]
pub(super) struct Intro {
    start: u64,
    left: u8,
}

impl Intro {
    pub(super) fn after_first(stream: &Stream, cursor: File) -> Self {
        Self {
            start: stream.frame_start(cursor),
            left: 32,
        }
    }

    pub(super) fn skip(&mut self, stream: &Stream, cursor: File) -> bool {
        // RFC 9639 sections 9.1-9.3. A frame with two constant subframes,
        // header, and CRC fits in 32 bytes. Use size as a heuristic and
        // cap the extra work at 32 packets (1 KiB of encoded data).
        let end = stream.frame_start(cursor);
        if self.left == 0 || end - self.start > 32 {
            self.left = 0;
            return false;
        }
        self.left -= 1;
        self.start = end;
        true
    }
}

pub(super) struct Stream {
    decoder: FlacFrameDecoder,
    pub(super) block: usize,
    pub(super) rate48: bool,
    precision: u8,
    max_bytes: usize,
    pub(super) remaining: Option<u64>,
    // A sync word can straddle two reads. Preserve the preceding byte
    // plus at most one read before lending the packet to the other deck.
    tail: [u8; SECTOR + 1],
    len: usize,
    // The cursor at or just before the next sync word. A bookmark
    // copies this cursor and the byte count to skip, never the tail.
    anchor: File,
    latest: File,
    skip: usize,
}

/// The caller has consumed the fLaC marker. RFC 9639 sections 8.1 and
/// 8.2 require a 34-byte STREAMINFO block before any optional metadata.
pub(super) async fn start<D: BlockDevice>(
    volume: &mut Volume<D>,
    file: &mut File,
    packet: &mut Packet,
    pcm: &mut Planes,
    slot: &mut Option<Stream>,
    index: &mut super::seek::Index,
) -> Result<Outcome, Error<D::Error>> {
    if volume.read_file(file, &mut packet[..38]).await? != 38
        || packet[0] & 0x7f != 0
        || packet[1..4] != [0, 0, 34]
    {
        return Ok(Outcome::Failed);
    }
    let mut last = packet[0] & 0x80 != 0;
    let Ok(info) = FlacStreamInfo::parse(&packet[4..38]) else {
        return Ok(Outcome::Failed);
    };
    if info.channels != 2 {
        return Ok(Outcome::Unsupported(Format::Channels));
    }
    let Some(rate48) = super::clock(info.sample_rate) else {
        return Ok(Outcome::Unsupported(Format::Rate(info.sample_rate)));
    };
    let block = usize::from(info.block_len_max);
    if block > BLOCK {
        return Ok(Outcome::Unsupported(Format::Block));
    }
    let max_bytes = match usize::try_from(info.frame_byte_len_max) {
        Ok(0) => LIMIT,
        Ok(n) if n <= LIMIT => n,
        _ => return Ok(Outcome::Unsupported(Format::Packet)),
    };

    // Each metadata length is a big-endian 24-bit body size. Skip
    // pictures and seek tables in place, even if larger than our RAM.
    while !last {
        if volume.read_file(file, &mut packet[..4]).await? != 4
            || matches!(packet[0] & 0x7f, 0 | 127)
        {
            return Ok(Outcome::Failed);
        }
        last = packet[0] & 0x80 != 0;
        let size = u32::from_be_bytes([0, packet[1], packet[2], packet[3]]);
        let end = file.position() + u64::from(size);
        if end > file.size() {
            return Ok(Outcome::Failed);
        }
        if size != 0 {
            volume.seek(file, end).await?;
        }
        embassy_futures::yield_now().await;
    }

    let Ok(decoder) = FlacFrameDecoder::try_new(&info) else {
        return Ok(Outcome::Failed);
    };
    index.origin(*file);
    let stream = slot.insert(Stream {
        decoder,
        block,
        rate48,
        precision: u8::try_from(info.bits_per_sample).unwrap_or(32),
        max_bytes,
        remaining: info.n_samples,
        tail: [0; SECTOR + 1],
        len: 0,
        anchor: *file,
        latest: *file,
        skip: 0,
    });
    stream.next(volume, file, packet, pcm).await
}

impl Stream {
    /// Estimate the USB time in ms per source second for the remaining
    /// stream. A silent intro can fit several seconds in a single sector,
    /// leaving the normal timed decode windows with no USB reads at all.
    pub(super) async fn read_floor<D: BlockDevice>(
        &self,
        volume: &mut Volume<D>,
        mut cursor: File,
        packet: &mut Packet,
        cycles: &mut impl FnMut() -> u32,
    ) -> Result<u16, Error<D::Error>> {
        // Drain one run of read-ahead, ending on a sector boundary.
        // Keep the timed payload at 8 KiB for both read widths.
        const RUN: usize = crate::browser::READ_SECTORS * SECTOR;
        const SAMPLE: usize = 16 * SECTOR;
        let left = cursor.size() - cursor.position();
        if left < (RUN + SAMPLE) as u64 || self.remaining == Some(0) {
            return Ok(0);
        }
        let offset = usize::try_from(cursor.position() % SECTOR as u64).unwrap_or_default();
        let skip = RUN - offset;
        if volume.read_file(&mut cursor, &mut packet[..skip]).await? != skip {
            return Err(Error::TruncatedFile);
        }
        let start = cycles();
        if volume.read_file(&mut cursor, &mut packet[..SAMPLE]).await? != SAMPLE {
            return Err(Error::TruncatedFile);
        }
        let ticks = u64::from(cycles().wrapping_sub(start));

        // RFC 9639 section 8.2 counts PCM frames per channel. At R Hz,
        // B remaining audio bytes span N/R seconds, so demand is B*R/N.
        // Include the next frame's buffered prefix but exclude metadata.
        // For an unknown total, budget verbatim stereo at source precision.
        let rate = u64::from(self.decoder.spec().rate);
        let bytes_per_second = match self.remaining {
            Some(n) => ((left + self.len as u64) * rate).div_ceil(n),
            None => (u64::from(self.precision) * rate).div_ceil(4),
        };
        // Scale the observed ticks per byte to ms per second. Corrupt
        // sample counts and very long stalls saturate toward refusal.
        let scale = SAMPLE as u64 * u64::from(fm1::time::Timers::CRYSTAL_HZ / 1000);
        let ms = ticks.saturating_mul(bytes_per_second).div_ceil(scale);
        Ok(u16::try_from(ms).unwrap_or(u16::MAX))
    }

    // The cursor includes lookahead for the next frame. Exclude it when
    // measuring a packet or finding the exact restart point.
    fn frame_start(&self, cursor: File) -> u64 {
        cursor.position() - self.len as u64
    }

    pub(super) fn bookmark(&self, cursor: File) -> (File, u16) {
        let start = self.frame_start(cursor);
        let skip = u16::try_from(start - self.anchor.position()).expect("FLAC sector");
        (self.anchor, skip)
    }

    /// FLAC frames are independently decodable (RFC 9639, section 9).
    /// Restart the packet scanner with no lookahead from the old location.
    pub(super) fn restore(&mut self, file: File, skip: u16, total: u64, frame: u64) {
        self.anchor = file;
        self.latest = file;
        self.skip = usize::from(skip);
        self.len = 0;
        if self.remaining.is_some() {
            self.remaining = Some(total - frame);
        }
    }

    fn decode(&mut self, data: &[u8], pcm: &mut Planes) -> Option<usize> {
        // Native frames carry their block size. No container trimming
        // or presentation timestamps participate in this forward stream.
        let mut planes = pcm.each_mut().map(|plane| plane.as_mut_slice());
        let frames = self.decoder.decode_into(data, &mut planes).ok()?;
        (1..=self.block).contains(&frames).then_some(frames)
    }

    fn accept(&mut self, frames: usize, tail: &[u8], eof: bool) -> Outcome {
        // An unknown total is legal. Otherwise the final frame must
        // account for exactly the samples declared by STREAMINFO.
        if let Some(left) = self.remaining {
            let Some(next) = left.checked_sub(frames as u64) else {
                return Outcome::Failed;
            };
            if (next == 0) != eof {
                return Outcome::Failed;
            }
            self.remaining = Some(next);
        }
        self.len = tail.len();
        self.tail[..self.len].copy_from_slice(tail);
        Outcome::Frame(frames)
    }

    pub(super) async fn next<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        file: &mut File,
        packet: &mut Packet,
        pcm: &mut Planes,
    ) -> Result<Outcome, Error<D::Error>> {
        if self.skip != 0 {
            let skip = core::mem::take(&mut self.skip);
            if volume.read_file(file, &mut packet[..skip]).await? != skip {
                return Ok(Outcome::Failed);
            }
        }
        // A sync word might start in one sector and end in the next.
        // Keep both cursors until the checksum resolves that ambiguity.
        let mut filled = self.len;
        packet[..filled].copy_from_slice(&self.tail[..filled]);
        let mut scan = 6;
        let mut first_candidate = true;
        let mut checked = 0;
        let mut crc = Crc16Ansi::new(0);
        loop {
            // RFC 9639 section 9.1 permits both blocking strategies.
            // The decoder checks the entire frame CRC (section 9.3) before
            // decoding and verifies exact padding. Let it check the first
            // candidate directly to avoid checksumming most frames twice.
            while scan + 1 < filled {
                if packet[scan] == 0xff && packet[scan + 1] & 0xfe == 0xf8 {
                    // Payload bytes may imitate sync. After a false match,
                    // filter later candidates with one incremental CRC over
                    // the prefix, including the footer. Its residue must
                    // be zero before we ask the decoder to try again.
                    let plausible = if first_candidate {
                        first_candidate = false;
                        true
                    } else {
                        crc.process_buf_bytes(&packet[checked..scan]);
                        checked = scan;
                        crc.crc() == 0
                    };
                    if plausible && let Some(n) = self.decode(&packet[..scan], pcm) {
                        if self.latest.position() <= file.position() - (filled - scan) as u64 {
                            self.anchor = self.latest;
                        }
                        return Ok(self.accept(n, &packet[scan..filled], false));
                    }
                }
                scan += 1;
            }

            // A final packet has no following sync. Its own checksum
            // and declared sample count must still agree at EOF.
            if filled > self.max_bytes
                && (filled == self.max_bytes + 2 || file.position() == file.size())
            {
                return Ok(if self.max_bytes < LIMIT {
                    Outcome::Failed
                } else {
                    Outcome::Unsupported(Format::Packet)
                });
            }
            if file.position() == file.size() {
                if filled == 0 {
                    return Ok(Outcome::End);
                }
                self.anchor = *file;
                return Ok(match self.decode(&packet[..filled], pcm) {
                    Some(n) => self.accept(n, &[], true),
                    None => Outcome::Failed,
                });
            }

            // Leave the last byte unclassified until its neighbor
            // arrives. Each byte is scanned once, including split sync.
            let offset = usize::try_from(file.position() % 512).unwrap_or_default();
            let end = (filled + SECTOR - offset).min(self.max_bytes + 2);
            self.anchor = self.latest;
            self.latest = *file;
            let n = volume.read_file(file, &mut packet[filled..end]).await?;
            if n == 0 {
                return Ok(Outcome::Failed);
            }
            filled += n;
            if filled >= 2 && (packet[0] != 0xff || packet[1] & 0xfe != 0xf8) {
                return Ok(Outcome::Failed);
            }
            if filled % 4096 < n {
                embassy_futures::yield_now().await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

    #[test]
    fn quiet_intro_cannot_hide_a_verbatim_flac_body() {
        let mut data = super::super::seek_tests::quiet_intro_flac(4);

        for (count, expected) in [(12 * 4096_u32, 518), (0, 517)] {
            data[22..26].copy_from_slice(&count.to_be_bytes());
            let files = [FileSpec {
                short: "QUIET   FLA",
                name: "",
                long: false,
                data: &data,
            }];
            embassy_futures::block_on(async {
                let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                    .await
                    .expect("mount");
                let mut file = volume.open_file("QUIET.FLA").await.expect("open");
                volume.seek(&mut file, 4).await.expect("marker");
                let mut packet = [0; LIMIT + 2];
                let mut pcm = [[0; BLOCK]; 2];
                let mut stream = None;
                assert!(matches!(
                    start(
                        &mut volume,
                        &mut file,
                        &mut packet,
                        &mut pcm,
                        &mut stream,
                        &mut { super::super::seek::Index::EMPTY }
                    )
                    .await,
                    Ok(Outcome::Frame(4096))
                ));
                let mut stream = stream.expect("stream");
                let warm = file.position();
                for _ in 0..3 {
                    assert!(matches!(
                        stream
                            .next(&mut volume, &mut file, &mut packet, &mut pcm)
                            .await,
                        Ok(Outcome::Frame(4096))
                    ));
                    assert_eq!(file.position(), warm);
                }

                // At 1.5 ms/sector, each 16,394-byte block takes 48.03 ms
                // for 4096 / 44100 seconds of music. Without a declared
                // total the estimate uses 16,384 bytes per stereo block.
                let mut ticks = u32::MAX - 600_000;
                let floor = stream
                    .read_floor(&mut volume, file, &mut packet, &mut || {
                        ticks = ticks.wrapping_add(24 * 24_000);
                        ticks
                    })
                    .await;
                assert_eq!(floor, Ok(expected));
                assert!(matches!(
                    stream
                        .next(&mut volume, &mut file, &mut packet, &mut pcm)
                        .await,
                    Ok(Outcome::Frame(4096))
                ));
            });
        }
    }

    #[test]
    fn both_sync_patterns_inside_a_frame_preserve_the_next_boundary() {
        // Two 4096-sample stereo blocks at 44.1 kHz, 16 bits per sample.
        // The first block has constant samples -8 and -7. Their encodings
        // imitate both legal sync words before the actual second header.
        let mut data = b"fLaC\x80\0\0\x22".to_vec();
        data.extend([0x10, 0, 0x10, 0, 0, 0, 0, 0, 0, 0]);
        data.extend([0x0a, 0xc4, 0x42, 0xf0, 0, 0, 0x20, 0]);
        data.extend([0; 16]);
        let frame = [
            0xff, 0xf8, 0xc9, 0x18, 0, 0xc2, 0, 0xff, 0xf8, 0, 0xff, 0xf9,
        ];
        let mut crc = Crc16Ansi::new(0);
        crc.process_buf_bytes(&frame);
        data.extend(frame);
        data.extend(crc.crc().to_be_bytes());
        data.extend([
            0xff, 0xf8, 0xc9, 0x18, 1, 0xc5, 0, 0, 0, 0, 0, 0, 0x2f, 0x9b,
        ]);

        let files = [FileSpec {
            short: "SYNC    FLA",
            name: "",
            long: false,
            data: &data,
        }];
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let mut file = volume.open_file("SYNC.FLA").await.expect("fixture");
            volume.seek(&mut file, 4).await.expect("skip fLaC");
            let mut packet = [0; LIMIT + 2];
            let mut pcm = [[0; BLOCK]; 2];
            let mut stream = None;
            assert!(matches!(
                start(
                    &mut volume,
                    &mut file,
                    &mut packet,
                    &mut pcm,
                    &mut stream,
                    &mut { super::super::seek::Index::EMPTY }
                )
                .await,
                Ok(Outcome::Frame(4096))
            ));
            assert_eq!([pcm[0][0], pcm[1][0]], [-8 << 16, -7 << 16]);
            let mut stream = stream.expect("first frame");
            assert!(matches!(
                stream
                    .next(&mut volume, &mut file, &mut packet, &mut pcm)
                    .await,
                Ok(Outcome::Frame(4096))
            ));
            assert_eq!([pcm[0][0], pcm[1][0]], [0, 0]);
            assert_eq!(stream.remaining, Some(0));
        });
    }
}
