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
        let Some(rate48) = super::clock(rate) else {
            return Err(Outcome::Unsupported(Format::Rate(rate)));
        };
        if !matches!(bits, 16 | 24) {
            return Err(Outcome::Unsupported(Format::Depth));
        }
        Ok(Self {
            rate48,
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
        // AIFF COMM stores the rate as an extended float with an explicit
        // integer bit. A normalized significand S and biased exponent E
        // mean S * 2^(E - 16383 - 63) Hz. Retain the half-Hz bit by
        // shifting S right by 16383 + 62 - E before rounding up.
        // Only exponents -1 through 31 can round to a positive u32.
        // Adding the bias 16383 gives 16382..=16414. Negative rates
        // set the sign bit, which also puts them outside that range.
        let field = |i: usize| u16::from_be_bytes([comm[i], comm[i + 1]]);
        let exponent = field(8);
        if !(16_382..=16_414).contains(&exponent) || comm[10] & 0x80 == 0 {
            return Err(Outcome::Unsupported(Format::Rate(0)));
        }
        let bytes = comm[10..18].try_into().map_err(|_| Outcome::Failed)?;
        let significand = u64::from_be_bytes(bytes);
        let twice = significand >> (16_383 + 62 - exponent);
        let Ok(rate) = u32::try_from(twice.div_ceil(2)) else {
            return Err(Outcome::Unsupported(Format::Rate(0)));
        };
        let big = if aifc {
            match comm.get(18..22) {
                Some(b"NONE" | b"twos") => true,
                Some(b"sowt") => false,
                _ => return Err(Outcome::Unsupported(Format::Encoding)),
            }
        } else {
            true
        };
        let mut stream = Self::new(rate, field(0), field(6), big)?;
        stream.remaining = word(&comm[2..], true);
        Ok(stream)
    }

    // Choose one layout per packet. Each fixed-size array is a complete
    // stereo frame, so neither channel needs a width or byte-order test
    // in the loop. Match the left-aligned FLAC planes, including the
    // low eight bits of 24-bit samples until conversion at publication.
    fn unpack(&self, raw: &[u8], pcm: &mut Planes) {
        let [left, right] = pcm;
        match (self.big, self.width) {
            (true, 2) => {
                for (i, &[a, b, c, d]) in raw.as_chunks::<4>().0.iter().enumerate() {
                    left[i] = i32::from_be_bytes([a, b, 0, 0]);
                    right[i] = i32::from_be_bytes([c, d, 0, 0]);
                }
            }
            (false, 2) => {
                for (i, &[a, b, c, d]) in raw.as_chunks::<4>().0.iter().enumerate() {
                    left[i] = i32::from_le_bytes([0, 0, a, b]);
                    right[i] = i32::from_le_bytes([0, 0, c, d]);
                }
            }
            (true, _) => {
                for (i, &[a, b, c, d, e, f]) in raw.as_chunks::<6>().0.iter().enumerate() {
                    left[i] = i32::from_be_bytes([a, b, c, 0]);
                    right[i] = i32::from_be_bytes([d, e, f, 0]);
                }
            }
            (false, _) => {
                for (i, &[a, b, c, d, e, f]) in raw.as_chunks::<6>().0.iter().enumerate() {
                    left[i] = i32::from_le_bytes([0, a, b, c]);
                    right[i] = i32::from_le_bytes([0, d, e, f]);
                }
            }
        }
    }

    fn count(&self) -> u32 {
        self.remaining
            .min(u32::try_from(FRAME).expect("PCM packet"))
    }

    // The intent is used only for body reads, never for seeking or
    // parsing. Leave the first packet and LOAD on the generic path.
    #[cfg(feature = "usb-queue")]
    pub(super) fn demand(&self, file: &File, second: bool) -> Option<super::super::PcmDemand> {
        if self.skip != 0 {
            return None;
        }
        let bytes = u64::from(self.count()) * 2 * self.width as u64;
        super::super::PcmDemand::new(file.position(), bytes, second)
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
        // Read at most one MPEG frame's worth of source samples and
        // stop exactly at the end of the declared audio extent.
        let n = self.count();
        let frames = usize::try_from(n).map_err(|_| Error::InvalidPosition)?;
        let stride = 2 * self.width;
        let len = frames.checked_mul(stride).ok_or(Error::InvalidPosition)?;
        let raw = packet.get_mut(..len).ok_or(Error::InvalidPosition)?;
        if volume.read_file(file, raw).await? != raw.len() {
            return Ok(Outcome::Failed);
        }
        self.unpack(raw, pcm);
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
