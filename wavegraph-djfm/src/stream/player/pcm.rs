//! Stereo integer PCM in RIFF/WAVE and FORM/AIFF. Keep the sample
//! extent and layout per deck and borrow the compressed codecs' packet
//! and planar output buffers for each turn. The next chunk may contain
//! tags, so the end of the audio is independent of the end of the file.
//!
//! See the [WAVE format](https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/WAVE/WAVE.html)
//! and [AIFF and AIFF-C chunks](https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/AIFF/AIFF.html).

use super::{FRAME, Format, Outcome, Packet, Planes};
use fm1_fat32::{BlockDevice, Error, File, Volume};

pub(super) struct Stream {
    pub(super) rate48: bool,
    pub(super) factor: u32,
    pub(super) origin: Option<File>,
    big: bool,
    width: usize,
    pub(super) remaining: u32,
    pub(super) skip: u32,
}

fn word(bytes: &[u8], big: bool) -> u32 {
    let value = [bytes[0], bytes[1], bytes[2], bytes[3]];
    if big {
        u32::from_be_bytes(value)
    } else {
        u32::from_le_bytes(value)
    }
}

impl Stream {
    fn new(rate: u32, channels: u16, bits: u16, big: bool) -> Result<Self, Outcome> {
        if channels != 2 {
            return Err(Outcome::Unsupported(Format::Channels));
        }
        let Some((rate48, factor)) = super::clock(rate) else {
            return Err(Outcome::Unsupported(Format::PcmRate));
        };
        if !matches!(bits, 16 | 24) {
            return Err(Outcome::Unsupported(Format::Depth));
        }
        Ok(Self {
            rate48,
            factor,
            origin: None,
            big,
            width: usize::from(bits / 8),
            remaining: 0,
            skip: 0,
        })
    }

    fn wave(fmt: &[u8]) -> Result<Self, Outcome> {
        if fmt.len() < 16 {
            return Err(Outcome::Failed);
        }
        // WAVE_FORMAT_EXTENSIBLE moves the format tag into a GUID.
        // Match the full PCM GUID so float and compressed encodings
        // can never reach the integer path. Require packed samples.
        let field = |i: usize| u16::from_le_bytes([fmt[i], fmt[i + 1]]);
        let bits = field(14);
        match field(0) {
            1 => {}
            0xfffe
                if fmt.len() >= 40
                    && field(16) >= 22
                    && field(18) == bits
                    && fmt[24..40]
                        == [1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113] => {}
            _ => return Err(Outcome::Unsupported(Format::Encoding)),
        }
        let stream = Self::new(word(&fmt[4..], false), field(2), bits, false)?;
        if usize::from(field(12)) != 2 * stream.width {
            return Err(Outcome::Failed);
        }
        Ok(stream)
    }

    fn aiff(comm: &[u8], aifc: bool) -> Result<Self, Outcome> {
        if comm.len() < 18 {
            return Err(Outcome::Failed);
        }
        // AIFF's extended sample rate has a sign, a 15-bit exponent
        // biased by 16383, and a 64-bit significand with an explicit
        // integer bit. Accept only positive, normalized numbers in the
        // three exponent ranges containing the supported clocks.
        if comm[8] != 0x40 || !(14..=16).contains(&comm[9]) || comm[10] & 0x80 == 0 {
            return Err(Outcome::Unsupported(Format::PcmRate));
        }
        let big = if aifc {
            match comm.get(18..22) {
                Some(b"NONE" | b"twos") => true,
                Some(b"sowt") => false,
                _ => return Err(Outcome::Unsupported(Format::Encoding)),
            }
        } else {
            true
        };
        let field = |i: usize| u16::from_be_bytes([comm[i], comm[i + 1]]);
        // Round the rate to the nearest Hz before matching a clock.
        // The exponent e = 0x4000 + comm[9] - 16383 = comm[9] + 1.
        // For the top 32 significand bits S, the rate in half-Hz units
        // is floor(S * 2^(e - 30)). The unused bits lie entirely below
        // this cutoff. Rounding the result upward after division by two
        // accepts tiny representation errors on either side of a clock.
        let exponent = comm[9] + 1;
        let twice = word(&comm[10..], true) >> (30 - exponent);
        let rate = twice.div_ceil(2);
        let mut stream = Self::new(rate, field(0), field(6), big)?;
        stream.remaining = word(&comm[2..], true);
        Ok(stream)
    }

    // Place the sign bit at bit 31 as in the FLAC decoder. Preserve
    // the low eight bits of 24-bit audio until after stereo averaging.
    fn sample(&self, s: &[u8]) -> i32 {
        match (self.big, self.width) {
            (true, 2) => i32::from_be_bytes([s[0], s[1], 0, 0]),
            (true, _) => i32::from_be_bytes([s[0], s[1], s[2], 0]),
            (false, 2) => i32::from_le_bytes([0, 0, s[0], s[1]]),
            (false, _) => i32::from_le_bytes([0, s[0], s[1], s[2]]),
        }
    }

    pub(super) async fn next<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        file: &mut File,
        packet: &mut Packet,
        pcm: &mut Planes,
    ) -> Result<Outcome, Error<D::Error>> {
        // The chunk parser has validated the entire stereo extent.
        // A frame index therefore determines the exact byte location,
        // independent of channel width, endianness, and trailing tags.
        if self.skip != 0 {
            let frames = core::mem::take(&mut self.skip).min(self.remaining);
            let next = file.position() + u64::from(frames) * 2 * self.width as u64;
            volume.seek(file, next).await?;
            self.remaining -= frames;
        }
        if self.remaining == 0 {
            return Ok(Outcome::End);
        }
        // One MP3-sized turn reuses the same room check in the mixer.
        // Never round the final turn up to a whole sector or block.
        let n = self.remaining.min(u32::try_from(FRAME).unwrap_or(u32::MAX));
        let frames = usize::try_from(n).map_err(|_| Error::InvalidPosition)?;
        let stride = 2 * self.width;
        let raw = &mut packet[..frames * stride];
        if volume.read_file(file, raw).await? != raw.len() {
            return Ok(Outcome::Failed);
        }
        for (i, pair) in raw.chunks_exact(stride).enumerate() {
            pcm[0][i] = self.sample(pair);
            pcm[1][i] = self.sample(&pair[self.width..]);
        }
        self.remaining -= n;
        Ok(Outcome::Frame(frames))
    }
}

/// The caller consumed the four-byte container marker. RIFF and FORM
/// share the same eight-byte chunk headers, with opposite byte orders.
/// Every chunk has an even file extent, but padding is outside its size.
pub(super) async fn start<D: BlockDevice>(
    volume: &mut Volume<D>,
    file: &mut File,
    packet: &mut Packet,
    pcm: &mut Planes,
    slot: &mut Option<Stream>,
) -> Result<Outcome, Error<D::Error>> {
    let big = &packet[..4] == b"FORM";
    if volume.read_file(file, &mut packet[..8]).await? != 8 {
        return Ok(Outcome::Failed);
    }
    let aifc = match (big, &packet[4..8]) {
        (true, b"AIFC") => true,
        (true, b"AIFF") | (false, b"WAVE") => false,
        _ => return Ok(Outcome::Unsupported(Format::Other)),
    };
    let end = file.position() - 4 + u64::from(word(packet, big));
    if end > file.size() {
        return Ok(Outcome::Failed);
    }

    // Remember both chunks so a COMM following SSND works too. Skip
    // artwork by file position without allocating its declared length.
    let mut layout = None;
    let mut audio = None;
    while file.position() + 8 <= end {
        if volume.read_file(file, &mut packet[..8]).await? != 8 {
            return Ok(Outcome::Failed);
        }
        let size = word(&packet[4..], big);
        let next = file.position() + u64::from(size) + u64::from(size & 1);
        if next > end {
            return Ok(Outcome::Failed);
        }
        match (big, &packet[..4]) {
            (false, b"fmt ") | (true, b"COMM") => {
                let n = usize::try_from(size.min(40)).map_err(|_| Error::InvalidPosition)?;
                let fmt = &mut packet[..n];
                if layout.is_some() || volume.read_file(file, fmt).await? != n {
                    return Ok(Outcome::Failed);
                }
                let parsed = if big {
                    Stream::aiff(fmt, aifc)
                } else {
                    Stream::wave(fmt)
                };
                match parsed {
                    Ok(stream) => layout = Some(stream),
                    Err(reason) => return Ok(reason),
                }
            }
            (false, b"data") => audio = Some((file.position(), size)),
            (true, b"SSND") => {
                // The offset counts bytes after the offset and block
                // size fields. COMM excludes any final alignment fill.
                if size < 8 || volume.read_file(file, &mut packet[..8]).await? != 8 {
                    return Ok(Outcome::Failed);
                }
                let offset = word(packet, true);
                let Some(bytes) = (size - 8).checked_sub(offset) else {
                    return Ok(Outcome::Failed);
                };
                audio = Some((file.position() + u64::from(offset), bytes));
            }
            _ => {}
        }
        if let (Some(stream), Some((start, bytes))) = (&mut layout, audio) {
            let stride = if stream.width == 2 { 4 } else { 6 };
            if big {
                if stream.remaining > bytes / stride {
                    return Ok(Outcome::Failed);
                }
            } else {
                if !bytes.is_multiple_of(stride) {
                    return Ok(Outcome::Failed);
                }
                stream.remaining = bytes / stride;
            }
            if file.position() != start {
                volume.seek(file, start).await?;
            }
            stream.origin = Some(*file);
            *slot = layout;
            break;
        }
        if file.position() != next {
            volume.seek(file, next).await?;
        }
        embassy_futures::yield_now().await;
    }
    let Some(stream) = slot else {
        return Ok(Outcome::Failed);
    };
    stream.next(volume, file, packet, pcm).await
}

#[cfg(test)]
mod tests;
