//! Native FLAC on an asynchronous, forward-only FAT cursor. The fork's
//! packet reader requires synchronous ReadAt. Here a sector at a time
//! feeds the same frame decoder, with bounded lookahead for each deck.

use super::{BLOCK, Format, LIMIT, Outcome, Packet, Planes};
use fm1_fat32::{BlockDevice, Error, File, Volume};
use symphonia_bundle_flac::{FlacFrameDecoder, FlacStreamInfo};
use symphonia_core::{
    checksum::Crc16Ansi,
    codecs::audio::AudioDecoderOptions,
    io::{BufReader, Monitor},
    packet::PacketRef,
    units::{Duration, Timestamp},
};

const SECTOR: usize = 512;

pub(super) struct Stream {
    decoder: FlacFrameDecoder,
    pub(super) block: usize,
    pub(super) rate48: bool,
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
) -> Result<Outcome, Error<D::Error>> {
    if volume.read_file(file, &mut packet[..38]).await? != 38
        || packet[0] & 0x7f != 0
        || packet[1..4] != [0, 0, 34]
    {
        return Ok(Outcome::Failed);
    }
    let mut last = packet[0] & 0x80 != 0;
    let Ok(info) = FlacStreamInfo::read(&mut BufReader::new(&packet[4..38])) else {
        return Ok(Outcome::Failed);
    };
    if info.channels.count() != 2 {
        return Ok(Outcome::Unsupported(Format::Channels));
    }
    if !matches!(info.sample_rate, 44100 | 48000) {
        return Ok(Outcome::Unsupported(Format::FlacRate));
    }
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

    let opts = AudioDecoderOptions::DEFAULT.gapless(false);
    let Ok(decoder) = FlacFrameDecoder::try_new(&info, &opts) else {
        return Ok(Outcome::Failed);
    };
    let stream = slot.insert(Stream {
        decoder,
        block,
        rate48: info.sample_rate == 48000,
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
    /// The reader may already have borrowed the next header into its
    /// lookahead. Subtract those bytes to find the exact restart point.
    pub(super) fn bookmark(&self, cursor: File) -> (File, u16) {
        let start = cursor.position() - self.len as u64;
        let skip = u16::try_from(start - self.anchor.position()).expect("FLAC sector");
        (self.anchor, skip)
    }

    /// FLAC frames are independently decodable (RFC 9639, section 9).
    /// Restart the packet scanner with no lookahead from the old location.
    pub(super) fn restore(&mut self, file: File, skip: u16, total: u64, frame: u32) {
        self.anchor = file;
        self.latest = file;
        self.skip = usize::from(skip);
        self.len = 0;
        if self.remaining.is_some() {
            self.remaining = Some(total - u64::from(frame));
        }
    }

    fn decode(&mut self, data: &[u8], pcm: &mut Planes) -> Option<usize> {
        // Native frames carry their block size. No container trimming
        // or presentation timestamps participate in this forward stream.
        let packet = PacketRef::new(0, Timestamp::new(0), Duration::new(0), data);
        let range = self.decoder.decode_into(&packet, pcm).ok()?;
        (range.start == 0 && (1..=self.block).contains(&range.end)).then_some(range.end)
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
            // Symphonia checks the entire frame CRC (section 9.3) before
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
                start(&mut volume, &mut file, &mut packet, &mut pcm, &mut stream).await,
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
