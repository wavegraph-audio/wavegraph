//! Bind a demuxed stream to one WaveGraph packet decoder at open time.
//! The worker retains its decoder, scratch, and native PCM buffers between
//! packets. Container timestamps stay in the reader.

#[cfg(any(
    feature = "mp3",
    feature = "wav",
    feature = "aiff",
    feature = "alac",
    feature = "flac",
    feature = "aac",
    feature = "vorbis"
))]
use super::codecs;
use symphonia::core::{codecs::audio::AudioCodecParameters, errors::Error as MediaError};
use wavegraph_codec::{AudioSpec, Error, Result};

pub(super) type Decoder = Box<dyn FnMut(&[u8], &mut Vec<i16>) -> Result<AudioSpec> + Send>;

pub(super) fn media_error(error: Error) -> MediaError {
    match error {
        Error::DecodeError(s) => MediaError::DecodeError(s),
        Error::Unsupported(s) => MediaError::Unsupported(s),
        Error::LimitError(s) => MediaError::LimitError(s),
        Error::UnexpectedEof => MediaError::DecodeError("truncated audio packet"),
        _ => MediaError::DecodeError("invalid audio packet"),
    }
}

// Select by the codec declared in the track, including for mixed-codec MP4
// containers. No decoder registry or fallback can enable extra formats.
pub(super) fn open(params: &AudioCodecParameters) -> Result<Decoder> {
    #[cfg(any(
        feature = "aac",
        feature = "alac",
        feature = "flac",
        feature = "vorbis"
    ))]
    let extra = params.extra_data.as_deref().unwrap_or_default();
    #[cfg(any(feature = "aac", feature = "wav", feature = "aiff"))]
    let spec = AudioSpec {
        rate: params.sample_rate.unwrap_or_default(),
        channels: params.channels.as_ref().map_or(0, |layout| layout.count()),
    };
    match params.codec {
        #[cfg(feature = "mp3")]
        codecs::CODEC_ID_MP3 => {
            use wavegraph_mp3::Mp3FrameDecoder;
            let mut decoder = Mp3FrameDecoder::new();
            let mut scratch = vec![0.; Mp3FrameDecoder::SCRATCH_LEN];
            Ok(planar(1152, move |packet, out| {
                let frames = decoder.decode_with_scratch(packet, out, &mut scratch)?;
                let spec = decoder
                    .spec()
                    .ok_or(Error::DecodeError("missing MP3 header"))?;
                Ok((spec, frames))
            }))
        }
        #[cfg(feature = "flac")]
        codecs::CODEC_ID_FLAC => {
            use wavegraph_flac::{FlacFrameDecoder, FlacStreamInfo};
            let info = FlacStreamInfo::parse(extra)?;
            let mut decoder = FlacFrameDecoder::try_new(&info)?;
            Ok(planar(
                usize::from(info.block_len_max),
                move |packet, out| {
                    let frames = decoder.decode_into(packet, out)?;
                    Ok((decoder.spec(), frames))
                },
            ))
        }
        #[cfg(feature = "aac")]
        codecs::CODEC_ID_AAC => {
            let mut decoder =
                wavegraph_aac::AacFrameDecoder::try_new(extra, spec.rate, spec.channels)?;
            Ok(planar(decoder.max_frames(), move |packet, out| {
                let frames = decoder.decode_into(packet, out)?;
                Ok((decoder.spec(), frames))
            }))
        }
        #[cfg(feature = "alac")]
        codecs::CODEC_ID_ALAC => {
            let mut decoder = wavegraph_alac::AlacFrameDecoder::try_new(extra)?;
            Ok(planar(decoder.max_frames(), move |packet, out| {
                let frames = decoder.decode_into(packet, out)?;
                Ok((decoder.spec(), frames))
            }))
        }
        #[cfg(feature = "vorbis")]
        codecs::CODEC_ID_VORBIS => {
            // The Ogg mapper concatenates the fixed-size identification
            // header and the setup packet, omitting the comment packet.
            let (ident, setup) = extra.split_at_checked(30).ok_or(Error::UnexpectedEof)?;
            let mut decoder =
                wavegraph_vorbis::VorbisFrameDecoder::<64>::try_new_owned(ident, setup)?;
            Ok(planar(decoder.max_frames(), move |packet, out| {
                let frames = decoder.decode_into(packet, out)?;
                Ok((decoder.spec(), frames))
            }))
        }
        #[cfg(any(feature = "wav", feature = "aiff"))]
        id => {
            let format = pcm_format(id).ok_or(Error::Unsupported("unknown PCM format"))?;
            let mut decoder = wavegraph_pcm::PcmFrameDecoder::try_new(
                format,
                spec,
                // WAVEFORMATEXTENSIBLE may leave the valid precision unspecified.
                params.bits_per_coded_sample.filter(|&bits| bits != 0),
            )?;
            Ok(Box::new(move |packet, converted| {
                let frames = packet.len() / decoder.frame_bytes();
                converted.resize(frames.saturating_mul(spec.channels), 0);
                decoder.decode_into(packet, converted)?;
                Ok(spec)
            }))
        }
        #[cfg(not(any(feature = "wav", feature = "aiff")))]
        _ => Err(Error::Unsupported("unsupported audio codec")),
    }
}

// All compressed formats produce native, planar samples. Delay quantization
// until after prediction, joint stereo reconstruction, and overlap-add.
#[cfg(any(
    feature = "mp3",
    feature = "flac",
    feature = "aac",
    feature = "alac",
    feature = "vorbis"
))]
fn planar<T: Copy + Default + Send + symphonia::core::audio::conv::IntoSample<i16> + 'static>(
    capacity: usize,
    mut decode: impl FnMut(&[u8], &mut [&mut [T]]) -> Result<(AudioSpec, usize)> + Send + 'static,
) -> Decoder {
    let mut left = vec![T::default(); capacity];
    let mut right = vec![T::default(); capacity];
    Box::new(move |packet, converted| {
        let (spec, frames) = decode(packet, &mut [&mut left, &mut right])?;
        converted.clear();
        let first = &left[..frames];
        match spec.channels {
            1 => converted.extend(first.iter().map(|&v| v.into_sample())),
            2 => converted.extend(
                first
                    .iter()
                    .zip(&right)
                    .flat_map(|(&l, &r)| [l.into_sample(), r.into_sample()]),
            ),
            _ => return Err(Error::Unsupported("expected mono or stereo audio")),
        }
        Ok(spec)
    })
}

#[cfg(any(feature = "wav", feature = "aiff"))]
pub(super) fn pcm_format(
    id: symphonia::core::codecs::audio::AudioCodecId,
) -> Option<wavegraph_pcm::PcmFormat> {
    use wavegraph_pcm::PcmFormat;
    Some(match id {
        codecs::CODEC_ID_PCM_S8 => PcmFormat::S8,
        codecs::CODEC_ID_PCM_U8 => PcmFormat::U8,
        codecs::CODEC_ID_PCM_S16LE => PcmFormat::S16Le,
        codecs::CODEC_ID_PCM_S16BE => PcmFormat::S16Be,
        codecs::CODEC_ID_PCM_U16LE => PcmFormat::U16Le,
        codecs::CODEC_ID_PCM_U16BE => PcmFormat::U16Be,
        codecs::CODEC_ID_PCM_S24LE => PcmFormat::S24Le,
        codecs::CODEC_ID_PCM_S24BE => PcmFormat::S24Be,
        codecs::CODEC_ID_PCM_U24LE => PcmFormat::U24Le,
        codecs::CODEC_ID_PCM_U24BE => PcmFormat::U24Be,
        codecs::CODEC_ID_PCM_S32LE => PcmFormat::S32Le,
        codecs::CODEC_ID_PCM_S32BE => PcmFormat::S32Be,
        codecs::CODEC_ID_PCM_U32LE => PcmFormat::U32Le,
        codecs::CODEC_ID_PCM_U32BE => PcmFormat::U32Be,
        codecs::CODEC_ID_PCM_F32LE => PcmFormat::F32Le,
        codecs::CODEC_ID_PCM_F32BE => PcmFormat::F32Be,
        codecs::CODEC_ID_PCM_F64LE => PcmFormat::F64Le,
        codecs::CODEC_ID_PCM_F64BE => PcmFormat::F64Be,
        codecs::CODEC_ID_PCM_ALAW => PcmFormat::ALaw,
        codecs::CODEC_ID_PCM_MULAW => PcmFormat::MuLaw,
        _ => return None,
    })
}
