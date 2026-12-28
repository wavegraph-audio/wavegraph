//! Decode one page at a time. Only the decoder worker owns this state.

use crate::{CHUNK_FRAMES, FRAME_BYTES, SAMPLE_RATE};
use core::mem;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use wavegraph_codec::{
    Error,
    container::{PacketReader, Source, Tags},
};

mod decoder;

const CHUNK_BYTES: usize = CHUNK_FRAMES * FRAME_BYTES;

trait Input: Read + Seek + Send {}
impl<T: Read + Seek + Send> Input for T {}

// Small header probes and sequential packets share a buffer. Remember the
// logical position to avoid a system call per field. Preserve OS errors at
// this boundary without imposing std::io on the codec crates.
struct FileSource {
    reader: BufReader<Box<dyn Input>>,
    position: u64,
    len: Option<u64>,
    error: Option<io::Error>,
}

impl FileSource {
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if offset != self.position {
            let delta = i128::from(offset).saturating_sub(i128::from(self.position));
            if let Ok(delta) = i64::try_from(delta) {
                self.reader.seek_relative(delta)?;
            } else {
                self.reader.seek(SeekFrom::Start(offset))?;
            }
            self.position = offset;
        }
        let len = self.reader.read(buf)?;
        self.position = offset
            .checked_add(u64::try_from(len).map_err(io::Error::other)?)
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok(len)
    }

    fn resolve<T>(&mut self, result: wavegraph_codec::Result<T>) -> io::Result<T> {
        if let Some(error) = self.error.take() {
            return Err(error);
        }
        result.map_err(invalid)
    }
}

impl Source for FileSource {
    fn byte_len(&self) -> Option<u64> {
        self.len
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> wavegraph_codec::Result<usize> {
        self.read(offset, buf).map_err(|error| {
            self.error = Some(error);
            Error::DecodeError("audio input failed")
        })
    }
}

fn invalid(error: Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

/// Keep the same open handle for the scan and the first packet.
pub(super) struct Probed {
    source: FileSource,
    stream: decoder::Stream,
}

pub(super) fn probe(
    input: impl Read + Seek + Send + 'static,
    len: Option<u64>,
    tags: &mut dyn Tags,
) -> io::Result<Probed> {
    let mut source = FileSource {
        reader: BufReader::with_capacity(32 * 1024, Box::new(input)),
        position: 0,
        len,
        error: None,
    };
    let result = decoder::probe(&mut source, tags);
    let stream = source.resolve(result)?;
    Ok(Probed { source, stream })
}

pub(super) struct PcmReader {
    source: FileSource,
    reader: Box<dyn PacketReader>,
    packet: Vec<u8>,
    decoder: decoder::Decoder,
    estimate: Option<usize>,
    resampler: Resampler,
    converted: Vec<i16>,
    pcm: Vec<u8>,
    eof: bool,
}

impl PcmReader {
    pub(super) fn open(Probed { source, stream }: Probed) -> io::Result<Self> {
        let rate = stream.spec.rate;
        let estimate = stream.frames.and_then(|frames| {
            // A final partial output interval still produces one sample.
            let count = u128::from(frames).checked_mul(u128::from(SAMPLE_RATE))?;
            usize::try_from(count.div_ceil(u128::from(rate))).ok()
        });
        let (reader, decoder) = (stream.start)().map_err(invalid)?;
        Ok(Self {
            source,
            reader,
            decoder,
            estimate,
            packet: Vec::new(),
            resampler: Resampler::new(rate),
            converted: Vec::new(),
            pcm: Vec::new(),
            eof: false,
        })
    }

    pub(super) fn estimated_frames(&self) -> Option<usize> {
        self.estimate
    }

    /// Return a full page, a short final page, or EOF. The caller can publish
    /// each page immediately and check cancellation before reading the next.
    pub(super) fn next_chunk(&mut self) -> io::Result<Option<Vec<u8>>> {
        while self.pcm.len() < CHUNK_BYTES && !self.eof {
            self.read_packet()?;
        }
        if self.pcm.is_empty() {
            return Ok(None);
        }
        if self.pcm.len() <= CHUNK_BYTES {
            return Ok(Some(mem::take(&mut self.pcm)));
        }
        Ok(Some(self.pcm.drain(..CHUNK_BYTES).collect()))
    }

    fn read_packet(&mut self) -> io::Result<()> {
        let packet = self.reader.next(&mut self.source, &mut self.packet);
        let Some(trim) = self.source.resolve(packet)? else {
            self.resampler.finish(&mut self.pcm);
            self.eof = true;
            return Ok(());
        };
        let spec = (self.decoder)(&self.packet, &mut self.converted).map_err(invalid)?;
        if spec.rate != self.resampler.source_rate {
            return Err(invalid(Error::Unsupported(
                "sample rate changed during track",
            )));
        }

        // Decode even priming packets to maintain predictor and overlap history.
        // Discard padding before it can advance the resampler's phase.
        let samples = |n| {
            usize::try_from(n)
                .unwrap_or(usize::MAX)
                .saturating_mul(spec.channels)
        };
        let end = self.converted.len().saturating_sub(samples(trim.end));
        let data = &self.converted[samples(trim.start).min(end)..end];
        if spec.channels == 1 {
            self.resampler
                .push(data.iter().map(|&s| [s, s]), &mut self.pcm);
        } else {
            self.resampler
                .push(data.as_chunks::<2>().0.iter().copied(), &mut self.pcm);
        }
        Ok(())
    }
}

struct Resampler {
    source_rate: u32,
    phase: i64,
    previous: Option<[i16; 2]>,
}

impl Resampler {
    fn new(source_rate: u32) -> Self {
        Self {
            source_rate,
            phase: 0,
            previous: None,
        }
    }

    fn push(&mut self, frames: impl Iterator<Item = [i16; 2]>, out: &mut Vec<u8>) {
        if self.source_rate == SAMPLE_RATE {
            out.extend(frames.flatten().flat_map(i16::to_le_bytes));
            return;
        }
        for frame in frames {
            if let Some(previous) = self.previous.replace(frame) {
                self.interval(previous, frame, out);
            }
        }
    }

    fn finish(&mut self, out: &mut Vec<u8>) {
        if let Some(last) = self.previous.take() {
            self.interval(last, last, out);
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The phase fits the sum of two u32 rates; linear interpolation stays between the PCM16 endpoints."
    )]
    fn interval(&mut self, a: [i16; 2], b: [i16; 2], out: &mut Vec<u8>) {
        let rate = i64::from(SAMPLE_RATE);
        while self.phase < rate {
            for (first, next) in a.into_iter().zip(b) {
                let delta = i64::from(next) - i64::from(first);
                let value = i64::from(first) + delta * self.phase / rate;
                out.extend_from_slice(
                    &i16::try_from(value)
                        .expect("interpolated PCM16")
                        .to_le_bytes(),
                );
            }
            self.phase += i64::from(self.source_rate);
        }
        self.phase -= rate;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(any(feature = "mp3", feature = "aac"))]
    struct Ignore;
    #[cfg(any(feature = "mp3", feature = "aac"))]
    impl Tags for Ignore {
        fn text(&mut self, _: &str, _: &str) {}
    }

    #[cfg(any(feature = "mp3", feature = "aac"))]
    fn from_bytes(bytes: Vec<u8>) -> io::Result<PcmReader> {
        let len = u64::try_from(bytes.len()).map_err(io::Error::other)?;
        PcmReader::open(probe(io::Cursor::new(bytes), Some(len), &mut Ignore)?)
    }

    #[cfg(feature = "aac")]
    #[test]
    fn adts_after_a_large_leading_tag_streams_without_a_duration_estimate() -> io::Result<()> {
        // An ID3v2.3 tag containing 16 KiB of padding precedes a much shorter song.
        let mut tagged = b"ID3\x03\0\0\x00\x01\x00\x00".to_vec();
        tagged.resize(10 + 16_384, 0);
        tagged.extend_from_slice(include_bytes!("../tests/fixtures/raw.aac"));
        let mut reader = from_bytes(tagged)?;
        assert!(reader.estimated_frames().is_none());
        assert!(reader.next_chunk()?.is_some());
        Ok(())
    }

    #[cfg(feature = "mp3")]
    #[test]
    fn first_playable_page_does_not_require_duration_or_the_rest_of_the_file() -> io::Result<()> {
        struct Prefix(io::Cursor<Vec<u8>>);
        impl Read for Prefix {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                match self.0.read(out)? {
                    0 => Err(io::ErrorKind::WouldBlock.into()),
                    n => Ok(n),
                }
            }
        }
        impl Seek for Prefix {
            fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
                Err(io::ErrorKind::Unsupported.into())
            }
        }
        let mut frame = [0_u8; 417];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        let source = Prefix(io::Cursor::new(frame.repeat(32)));
        let mut reader = PcmReader::open(probe(source, None, &mut Ignore)?)?;
        assert!(reader.estimated_frames().is_none());
        let first = reader
            .next_chunk()?
            .expect("playable while input is pending");
        assert_eq!(first.len(), CHUNK_BYTES);
        Ok(())
    }

    #[test]
    fn packet_boundaries_preserve_the_resampling_phase_and_final_frame() {
        for rate in [8_000, 22_050, 32_000, 44_100, 48_000] {
            let input: Vec<_> = (0_i16..480).map(|i| [i * 60, -i * 25]).collect();
            let mut output = Vec::new();
            let mut resampler = Resampler::new(rate);
            for part in input.chunks(7) {
                resampler.push(part.iter().copied(), &mut output);
            }
            resampler.finish(&mut output);

            let source_rate = u64::from(rate);
            let graph_rate = u64::from(SAMPLE_RATE);
            let len = (480 * graph_rate).div_ceil(source_rate);
            assert_eq!(output.len() as u64, len * 4);
            for (n, bytes) in (0_u64..).zip(output.as_chunks::<4>().0) {
                let index = usize::try_from(n * source_rate / graph_rate).expect("fixture index");
                let fraction = i64::try_from(n * source_rate % graph_rate).expect("fraction");
                let next = input[(index + 1).min(479)];
                for ((a, b), raw) in input[index]
                    .into_iter()
                    .zip(next)
                    .zip(bytes.as_chunks::<2>().0)
                {
                    let expected =
                        i64::from(a) + i64::from(b - a) * fraction / i64::from(SAMPLE_RATE);
                    assert_eq!(i64::from(i16::from_le_bytes(*raw)), expected);
                }
            }
        }
    }

    #[cfg(feature = "mp3")]
    #[test]
    fn duration_estimate_does_not_trim_a_headerless_vbr_recording() -> io::Result<()> {
        let mut mp3 = Vec::new();
        for (bitrate_byte, length, count) in [(0xe0, 1044, 20), (0x90, 417, 80)] {
            let mut frame = vec![0; length];
            frame[..4].copy_from_slice(&[0xff, 0xfb, bitrate_byte, 0x00]);
            for _ in 0..count {
                mp3.extend_from_slice(&frame);
            }
        }
        let mut reader = from_bytes(mp3)?;
        let expected = 100 * 1152;
        assert!(reader.estimated_frames().is_some_and(|n| n < expected));
        let mut count = 0;
        while let Some(page) = reader.next_chunk()? {
            count += page.len() / 4;
        }
        assert_eq!(count, expected);
        Ok(())
    }
}
