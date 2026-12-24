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
    });
    stream.next(volume, file, packet, pcm).await
}

impl Stream {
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
        let mut filled = self.len;
        packet[..filled].copy_from_slice(&self.tail[..filled]);
        let mut scan = 6;
        let mut checked = 0;
        let mut crc = Crc16Ansi::new(0);
        loop {
            // RFC 9639 section 9.1 permits both blocking strategies.
            // Sync can also occur inside compressed data. Test the CRC
            // of the prefix including its footer (section 9.3). Only a
            // complete decode with exact padding confirms the boundary.
            while scan + 1 < filled {
                if packet[scan] == 0xff && packet[scan + 1] & 0xfe == 0xf8 {
                    crc.process_buf_bytes(&packet[checked..scan]);
                    checked = scan;
                    if crc.crc() == 0
                        && let Some(n) = self.decode(&packet[..scan], pcm)
                    {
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
                return Ok(match self.decode(&packet[..filled], pcm) {
                    Some(n) => self.accept(n, &[], true),
                    None => Outcome::Failed,
                });
            }

            // Leave the last byte unclassified until its neighbor
            // arrives. Each byte is scanned once, including split sync.
            let offset = usize::try_from(file.position() % 512).unwrap_or_default();
            let end = (filled + SECTOR - offset).min(self.max_bytes + 2);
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
