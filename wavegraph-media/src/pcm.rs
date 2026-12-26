//! Decode one page at a time. Only the decoder worker owns this state.

use crate::SAMPLE_RATE;
use core::mem;
use std::{io, path::Path, sync::LazyLock};
use symphonia::core::{
    codecs::audio::{AudioCodecId, AudioCodecParameters, well_known as codecs},
    errors::Error,
    formats::{
        FormatReader, Track,
        probe::{Hint, Probe},
        well_known::FORMAT_ID_ADTS,
    },
    io::MediaSourceStream,
};

use super::CHUNK_FRAMES;

mod decoder;

const CHUNK_BYTES: usize = CHUNK_FRAMES * 4;

pub(super) struct PcmReader {
    format: Box<dyn FormatReader>,
    decoder: decoder::Decoder,
    gapless: bool,
    track_id: u32,
    aiff_frames_left: Option<u64>,
    estimate: Option<usize>,
    resampler: Option<Resampler>,
    converted: Vec<i16>,
    pcm: Vec<u8>,
    eof: bool,
}

// Register the containers selected by WaveGraph even if another dependency
// enables additional Symphonia features in the same binary.
static FORMATS: LazyLock<Probe> = LazyLock::new(|| {
    let mut probe = Probe::default();
    probe.register_metadata::<symphonia::default::meta::Id3v2Reader<'_>>();
    #[cfg(feature = "mp3")]
    probe.register_metadata::<symphonia::default::meta::Id3v1Reader<'_>>();
    #[cfg(feature = "mp3")]
    probe.register_format::<symphonia::default::formats::MpaReader<'_>>();
    #[cfg(feature = "wav")]
    probe.register_format::<symphonia::default::formats::WavReader<'_>>();
    #[cfg(feature = "aiff")]
    probe.register_format::<symphonia::default::formats::AiffReader<'_>>();
    #[cfg(feature = "flac")]
    probe.register_format::<symphonia::default::formats::FlacReader<'_>>();
    #[cfg(feature = "vorbis")]
    probe.register_format::<symphonia::default::formats::OggReader<'_>>();
    #[cfg(any(feature = "aac", feature = "alac"))]
    probe.register_format::<symphonia::default::formats::IsoMp4Reader<'_>>();
    #[cfg(feature = "aac")]
    probe.register_format::<symphonia::default::formats::AdtsReader<'_>>();
    probe
});

pub(super) fn probe<'s>(
    path: &Path,
    stream: MediaSourceStream<'s>,
) -> Result<Box<dyn FormatReader + 's>, Error> {
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|ext| ext.to_str()) {
        hint.with_extension(extension);
    }
    FORMATS.probe(&hint, stream, Default::default(), Default::default())
}

fn codec_enabled(codec: AudioCodecId) -> bool {
    match codec {
        codecs::CODEC_ID_MP3 => cfg!(feature = "mp3"),
        codecs::CODEC_ID_FLAC => cfg!(feature = "flac"),
        codecs::CODEC_ID_VORBIS => cfg!(feature = "vorbis"),
        codecs::CODEC_ID_AAC => cfg!(feature = "aac"),
        codecs::CODEC_ID_ALAC => cfg!(feature = "alac"),
        #[cfg(any(feature = "wav", feature = "aiff"))]
        _ => decoder::pcm_format(codec).is_some(),
        #[cfg(not(any(feature = "wav", feature = "aiff")))]
        _ => false,
    }
}

/// An MP4 can also contain video, subtitles, or audio with a disabled codec.
pub(super) fn audio_track(
    format: &dyn FormatReader,
) -> Result<(&Track, &AudioCodecParameters), Error> {
    format
        .tracks()
        .iter()
        .find_map(|track| {
            let params = track.codec_params.as_ref()?.audio()?;
            let playable = codec_enabled(params.codec)
                && params
                    .channels
                    .as_ref()
                    .is_none_or(|channels| (1..=2).contains(&channels.count()));
            playable.then_some((track, params))
        })
        .ok_or(Error::Unsupported(
            "no supported mono or stereo audio track",
        ))
}

impl PcmReader {
    pub(super) fn open(
        format: Box<dyn FormatReader>,
        aiff_frames: Option<u64>,
    ) -> Result<Self, Error> {
        let (track, params) = audio_track(format.as_ref())?;
        // MP3 without explicit gapless information can report a bitrate-based
        // frame count. Trimming to that estimate discards valid VBR audio.
        let gapless = params.codec != codecs::CODEC_ID_MP3
            || track.delay.is_some()
            || track.padding.is_some();
        // ADTS has no duration header. Publish its length when decoding finishes.
        let estimate = if format.format_info().format == FORMAT_ID_ADTS {
            None
        } else if let Some(frames) = aiff_frames {
            params
                .sample_rate
                .and_then(|rate| output_frames(frames, 1, rate))
        } else if let (Some(duration), Some(base)) = (track.duration, track.time_base) {
            output_frames(duration.get(), base.numer.get(), base.denom.get())
        } else {
            track
                .num_frames
                .zip(params.sample_rate)
                .and_then(|(frames, rate)| output_frames(frames, 1, rate))
        };
        Ok(Self {
            decoder: decoder::open(params).map_err(decoder::media_error)?,
            gapless,
            track_id: track.id,
            aiff_frames_left: aiff_frames,
            estimate,
            format,
            resampler: None,
            converted: Vec::new(),
            pcm: Vec::new(),
            eof: false,
        })
    }

    /// Headers may supply an exact duration, a bitrate estimate, or neither.
    pub(super) fn estimated_frames(&self) -> Option<usize> {
        self.estimate
    }

    /// Return a full page, a short final page, or EOF. The caller can publish
    /// each page immediately and check cancellation before reading the next.
    pub(super) fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, Error> {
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

    fn read_packet(&mut self) -> Result<(), Error> {
        let packet = match self.format.next_packet() {
            Err(Error::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof => None,
            result => result?,
        };
        let Some(packet) = packet else {
            if let Some(resampler) = &mut self.resampler {
                resampler.finish(&mut self.pcm);
            }
            self.eof = true;
            return Ok(());
        };
        if packet.track_id != self.track_id {
            return Ok(());
        }
        let spec =
            (self.decoder)(&packet.data, &mut self.converted).map_err(decoder::media_error)?;
        if spec.rate == 0 {
            return Err(Error::DecodeError("missing audio sample rate"));
        }
        let resampler = self
            .resampler
            .get_or_insert_with(|| Resampler::new(spec.rate));
        if spec.rate != resampler.source_rate {
            return Err(Error::Unsupported("sample rate changed during track"));
        }
        let channels = spec.channels;
        if !(1..=2).contains(&channels) {
            return Err(Error::Unsupported("expected mono or stereo audio"));
        }
        // Decoder history includes priming and padding. Discard those samples
        // only at the container boundary, before advancing resampler phase.
        let mut samples = self.converted.as_slice();
        if self.gapless {
            let trim = |n| {
                usize::try_from(n)
                    .unwrap_or(usize::MAX)
                    .saturating_mul(channels)
            };
            let end = samples.len().saturating_sub(trim(packet.trim_end.get()));
            samples = &samples[trim(packet.trim_start.get()).min(end)..end];
        }
        // COMM gives the exact sample count even when metadata follows SSND.
        if let Some(remaining) = &mut self.aiff_frames_left {
            let decoded_frames = if channels == 1 {
                samples.len()
            } else {
                samples.len() / 2
            };
            let frames = decoded_frames.min(usize::try_from(*remaining).unwrap_or(usize::MAX));
            samples = &samples[..frames.saturating_mul(channels)];
            *remaining = remaining.saturating_sub(frames as u64);
        }
        if channels == 1 {
            resampler.push(samples.iter().map(|&s| [s, s]), &mut self.pcm);
        } else {
            resampler.push(samples.as_chunks::<2>().0.iter().copied(), &mut self.pcm);
        }
        if self.aiff_frames_left == Some(0) {
            resampler.finish(&mut self.pcm);
            self.eof = true;
        }
        Ok(())
    }
}

fn output_frames(ticks: u64, numer: u32, denom: u32) -> Option<usize> {
    let count = u128::from(ticks)
        .checked_mul(u128::from(numer))?
        .checked_mul(u128::from(SAMPLE_RATE))?;
    let denom = core::num::NonZeroU32::new(denom)?;
    usize::try_from(count.div_ceil(u128::from(denom.get()))).ok()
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

    #[cfg(feature = "aac")]
    #[test]
    fn adts_after_a_large_leading_tag_streams_without_a_duration_estimate() -> Result<(), Error> {
        // An ID3v2.3 tag containing 16 KiB of padding precedes a much shorter song.
        let mut tagged = b"ID3\x03\0\0\x00\x01\x00\x00".to_vec();
        tagged.resize(10 + 16_384, 0);
        tagged.extend_from_slice(include_bytes!("../tests/fixtures/raw.aac"));
        let stream = MediaSourceStream::new(Box::new(io::Cursor::new(tagged)), Default::default());
        let mut reader = PcmReader::open(probe(Path::new("short.aac"), stream)?, None)?;
        assert!(reader.estimated_frames().is_none());
        assert!(reader.next_chunk()?.is_some());
        Ok(())
    }

    #[cfg(feature = "mp3")]
    #[test]
    fn first_playable_page_does_not_require_duration_or_the_rest_of_the_file() -> Result<(), Error>
    {
        use io::Read as _;
        use symphonia::core::io::ReadOnlySource;

        struct Unavailable;

        impl io::Read for Unavailable {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::WouldBlock.into())
            }
        }

        let mut frame = [0_u8; 417];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        let source = ReadOnlySource::new(io::Cursor::new(frame.repeat(32)).chain(Unavailable));
        let stream = MediaSourceStream::new(Box::new(source), Default::default());
        let mut reader = PcmReader::open(probe(Path::new("set.mp3"), stream)?, None)?;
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
    fn duration_estimate_does_not_trim_a_headerless_vbr_recording() -> Result<(), Error> {
        let mut mp3 = Vec::new();
        for (bitrate_byte, length, count) in [(0xe0, 1044, 20), (0x90, 417, 80)] {
            let mut frame = vec![0; length];
            frame[..4].copy_from_slice(&[0xff, 0xfb, bitrate_byte, 0x00]);
            for _ in 0..count {
                mp3.extend_from_slice(&frame);
            }
        }
        let stream = MediaSourceStream::new(Box::new(io::Cursor::new(mp3)), Default::default());
        let mut reader = PcmReader::open(probe(Path::new("vbr.mp3"), stream)?, None)?;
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
