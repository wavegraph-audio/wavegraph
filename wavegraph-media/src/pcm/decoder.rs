//! Select one enabled container and bind its packet reader to a decoder.
//! A library scan stops at the header. Playback constructs the decoder and
//! reusable scratch only after the caller accepts the track.

#[cfg(any(feature = "aac", feature = "alac"))]
use wavegraph_codec::container::mp4::{self, Codec};
use wavegraph_codec::{
    AudioSpec, Error, Result,
    container::{PacketReader, Source, Tags, id3},
};

pub(super) type Decoder = Box<dyn FnMut(&[u8], &mut Vec<i16>) -> Result<AudioSpec> + Send>;
type Start = Box<dyn FnOnce() -> Result<(Box<dyn PacketReader>, Decoder)> + Send>;

pub(super) struct Stream {
    pub spec: AudioSpec,
    pub frames: Option<u64>,
    pub start: Start,
}

#[cfg(any(
    feature = "mp3",
    feature = "wav",
    feature = "aiff",
    feature = "alac",
    feature = "flac",
    feature = "aac",
    feature = "vorbis"
))]
fn bind<R: PacketReader + 'static>(
    mut track: wavegraph_codec::container::Track<R>,
    open: impl FnOnce(&mut R, AudioSpec, &[u8]) -> Result<Decoder> + Send + 'static,
) -> Result<Stream> {
    let spec = track.spec;
    if spec.rate == 0 || !(1..=2).contains(&spec.channels) {
        return Err(Error::Unsupported(
            "expected mono or stereo audio at a nonzero rate",
        ));
    }
    Ok(Stream {
        spec,
        frames: track.frames,
        start: Box::new(move || {
            let decoder = open(&mut track.reader, spec, &track.extra)?;
            Ok((Box::new(track.reader), decoder))
        }),
    })
}

// Identify the envelope before testing features. A disabled container must
// never fall through to an enabled reader's sync search inside the payload.
enum Container {
    Pcm,
    Disabled,
    Flac,
    Ogg,
    Movie,
    Adts,
    Other,
}

fn identify(prefix: &[u8; 8]) -> Container {
    match (&prefix[..4], &prefix[4..]) {
        (b"RIFF", _) if cfg!(feature = "wav") => Container::Pcm,
        (b"FORM", _) if cfg!(feature = "aiff") => Container::Pcm,
        (b"RIFF" | b"FORM", _) => Container::Disabled,
        (b"fLaC", _) => Container::Flac,
        (b"OggS", _) => Container::Ogg,
        (_, b"ftyp" | b"moov" | b"free" | b"wide" | b"mdat" | b"skip") => Container::Movie,
        _ if prefix[0] == 0xff && prefix[1] & 0xf6 == 0xf0 => Container::Adts,
        _ => Container::Other,
    }
}

pub(super) fn probe(source: &mut dyn Source, tags: &mut dyn Tags) -> Result<Stream> {
    let end = source.byte_len();
    let offset = id3::read(source, 0, end, tags)?;
    let mut prefix = [0; 8];
    source.read_exact_at(offset, &mut prefix)?;
    match identify(&prefix) {
        #[cfg(any(feature = "wav", feature = "aiff"))]
        Container::Pcm => bind(
            wavegraph_pcm::container::open(source, offset, tags)?,
            |reader, _, _| Ok(pcm(reader.decoder())),
        ),
        #[cfg(feature = "flac")]
        Container::Flac => bind(
            wavegraph_flac::container::open(source, offset, tags)?,
            |_, _, extra| flac(extra),
        ),
        #[cfg(feature = "vorbis")]
        Container::Ogg => {
            let track = match wavegraph_vorbis::ogg::open(source, offset, tags) {
                #[cfg(feature = "flac")]
                Err(Error::Unsupported(_)) => {
                    return bind(
                        wavegraph_flac::container::open_ogg(source, offset, tags)?,
                        |_, _, extra| flac(extra),
                    );
                }
                result => result?,
            };
            bind(track, |reader, _, extra| {
                // The setup packet follows the fixed-size identification header.
                let (ident, setup) = extra.split_at_checked(30).ok_or(Error::UnexpectedEof)?;
                let mut decoder =
                    wavegraph_vorbis::VorbisFrameDecoder::<64>::try_new_owned(ident, setup)?;
                reader.configure(&decoder)?;
                planar(decoder.max_frames(), move |packet, out| {
                    let frames = decoder.decode_into(packet, out)?;
                    Ok((decoder.spec(), frames))
                })
            })
        }
        #[cfg(any(feature = "aac", feature = "alac"))]
        Container::Movie => movie(source, offset, tags),
        #[cfg(feature = "aac")]
        Container::Adts => bind(
            wavegraph_aac::adts::open(source, offset)?,
            |_, spec, extra| aac(spec, extra),
        ),
        #[cfg(feature = "mp3")]
        Container::Other => bind(
            wavegraph_mp3::container::open(source, offset, tags)?,
            |_, _, _| mp3(),
        ),
        _ => Err(Error::Unsupported("unsupported audio format")),
    }
}

#[cfg(any(feature = "aac", feature = "alac"))]
fn movie(source: &mut dyn Source, offset: u64, tags: &mut dyn Tags) -> Result<Stream> {
    // A movie may contain video, disabled codecs, or multiple audio tracks.
    // Ask each enabled decoder to validate its own setup before selection.
    let (codec, track) = mp4::open(source, offset, tags, |codec, extra| match codec {
        #[cfg(feature = "aac")]
        Codec::Aac => wavegraph_aac::audio_specific_config(extra),
        #[cfg(feature = "alac")]
        Codec::Alac => Ok(wavegraph_alac::AlacFrameDecoder::try_new(extra)?.spec()),
        #[cfg(feature = "mp3")]
        Codec::Mp3(spec) => Ok(spec),
        #[cfg(feature = "flac")]
        Codec::Flac => {
            let info = wavegraph_flac::FlacStreamInfo::parse(extra)?;
            Ok(AudioSpec {
                rate: info.sample_rate,
                channels: info.channels,
            })
        }
        #[cfg(any(feature = "wav", feature = "aiff"))]
        Codec::Pcm(spec, format) => {
            Ok(wavegraph_pcm::PcmFrameDecoder::try_new(format, spec, None)?.spec())
        }
        _ => Err(Error::Unsupported("disabled MP4 codec")),
    })?;
    bind(track, move |_, _spec, extra| match codec {
        #[cfg(feature = "aac")]
        Codec::Aac => aac(_spec, extra),
        #[cfg(feature = "alac")]
        Codec::Alac => {
            let mut decoder = wavegraph_alac::AlacFrameDecoder::try_new(extra)?;
            planar(decoder.max_frames(), move |packet, out| {
                let frames = decoder.decode_into(packet, out)?;
                Ok((decoder.spec(), frames))
            })
        }
        #[cfg(feature = "mp3")]
        Codec::Mp3(_) => mp3(),
        #[cfg(feature = "flac")]
        Codec::Flac => flac(extra),
        #[cfg(any(feature = "wav", feature = "aiff"))]
        Codec::Pcm(_, format) => Ok(pcm(wavegraph_pcm::PcmFrameDecoder::try_new(
            format, _spec, None,
        )?)),
        _ => Err(Error::Unsupported("disabled MP4 codec")),
    })
}

#[cfg(any(feature = "wav", feature = "aiff"))]
fn pcm(mut decoder: wavegraph_pcm::PcmFrameDecoder) -> Decoder {
    let spec = decoder.spec();
    Box::new(move |packet, converted| {
        let frames = packet.len() / decoder.frame_bytes();
        let len = frames
            .checked_mul(spec.channels)
            .ok_or(Error::LimitError("PCM size"))?;
        super::prepare(converted, len)?;
        converted.resize(len, 0);
        decoder.decode_into(packet, converted)?;
        Ok(spec)
    })
}

#[cfg(feature = "mp3")]
fn mp3() -> Result<Decoder> {
    use wavegraph_mp3::Mp3FrameDecoder;
    let mut decoder = Mp3FrameDecoder::new();
    let mut scratch = samples(Mp3FrameDecoder::SCRATCH_LEN)?;
    planar(1152, move |packet, out| {
        let frames = decoder.decode_with_scratch(packet, out, &mut scratch)?;
        let spec = decoder
            .spec()
            .ok_or(Error::DecodeError("missing MP3 header"))?;
        Ok((spec, frames))
    })
}

#[cfg(feature = "flac")]
fn flac(extra: &[u8]) -> Result<Decoder> {
    use wavegraph_flac::{FlacFrameDecoder, FlacStreamInfo};
    let info = FlacStreamInfo::parse(extra)?;
    let mut decoder = FlacFrameDecoder::try_new(&info)?;
    planar(usize::from(info.block_len_max), move |packet, out| {
        let frames = decoder.decode_into(packet, out)?;
        Ok((decoder.spec(), frames))
    })
}

#[cfg(feature = "aac")]
fn aac(spec: AudioSpec, extra: &[u8]) -> Result<Decoder> {
    let mut decoder = wavegraph_aac::AacFrameDecoder::try_new(extra, spec.rate, spec.channels)?;
    planar(decoder.max_frames(), move |packet, out| {
        let frames = decoder.decode_into(packet, out)?;
        Ok((decoder.spec(), frames))
    })
}

#[cfg(any(
    feature = "mp3",
    feature = "flac",
    feature = "aac",
    feature = "alac",
    feature = "vorbis"
))]
fn samples<T: Copy + Default>(len: usize) -> Result<Vec<T>> {
    let mut buffer = Vec::new();
    super::prepare(&mut buffer, len)?;
    buffer.resize(len, T::default());
    Ok(buffer)
}

// Quantize after prediction, joint stereo reconstruction, and overlap-add.
#[cfg(any(
    feature = "mp3",
    feature = "flac",
    feature = "aac",
    feature = "alac",
    feature = "vorbis"
))]
fn planar<T: Copy + Default + Send + wavegraph_codec::IntoPcm16 + 'static>(
    capacity: usize,
    mut decode: impl FnMut(&[u8], &mut [&mut [T]]) -> Result<(AudioSpec, usize)> + Send + 'static,
) -> Result<Decoder> {
    // Each codec bounds its frames per channel before allocating here.
    let mut left = samples(capacity)?;
    let mut right = samples(capacity)?;
    Ok(Box::new(move |packet, converted| {
        let (spec, frames) = decode(packet, &mut [&mut left, &mut right])?;
        let short = Error::LimitError("decoded frame count exceeds output");
        let first = left.get(..frames).ok_or(short)?;
        if !(1..=2).contains(&spec.channels) {
            return Err(Error::Unsupported("expected mono or stereo audio"));
        }
        super::prepare(converted, frames.checked_mul(spec.channels).ok_or(short)?)?;
        if spec.channels == 1 {
            converted.extend(first.iter().map(|&v| v.into_pcm16()));
        } else {
            converted.extend(
                first
                    .iter()
                    .zip(right.get(..frames).ok_or(short)?)
                    .flat_map(|(&l, &r)| [l.into_pcm16(), r.into_pcm16()]),
            );
        }
        Ok(spec)
    }))
}
