//! Forward-only PCM reads for the pitch interpolator.

#[derive(Clone, Copy, Debug)]
pub(super) enum Pcm<'a, const CHANNELS: usize> {
    Raw(&'a [[[u8; 2]; CHANNELS]]),
    #[cfg(feature = "recording")]
    Shared(&'a [core::sync::atomic::AtomicI16]),
    #[cfg(feature = "ima-adpcm")]
    Ima {
        blocks: &'a [[u8; 64]],
        frames: u32,
    },
    #[cfg(feature = "packed-pcm")]
    Packed {
        clip: fm1_assets::pcm::PackedPcm16<'a>,
        predictive: bool,
    },
}

impl<'a, const CHANNELS: usize> Pcm<'a, CHANNELS> {
    pub(super) fn frames(self) -> u32 {
        match self {
            #[cfg(feature = "recording")]
            Self::Shared(frames) => u32::try_from(frames.len()).unwrap_or(u32::MAX),
            Self::Raw(frames) => u32::try_from(frames.len()).unwrap_or(u32::MAX),
            #[cfg(feature = "ima-adpcm")]
            Self::Ima { frames, .. } => frames,
            #[cfg(feature = "packed-pcm")]
            Self::Packed { clip, .. } => clip.frames(),
        }
    }

    pub(super) fn cursor(self) -> Cursor<'a, CHANNELS> {
        match self {
            Self::Raw(frames) => Cursor::Raw(frames.iter()),
            #[cfg(feature = "recording")]
            Self::Shared(frames) => Cursor::Shared(frames.iter()),
            #[cfg(feature = "ima-adpcm")]
            Self::Ima { blocks, .. } => Cursor::Ima(super::ima::Decoder::new(blocks)),
            #[cfg(feature = "packed-pcm")]
            Self::Packed { clip, predictive } => {
                if predictive {
                    Cursor::Predictive(clip.delta_samples())
                } else {
                    Cursor::Packed(clip.samples())
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum Cursor<'a, const CHANNELS: usize> {
    Raw(core::slice::Iter<'a, [[u8; 2]; CHANNELS]>),
    #[cfg(feature = "recording")]
    Shared(core::slice::Iter<'a, core::sync::atomic::AtomicI16>),
    #[cfg(feature = "ima-adpcm")]
    Ima(super::ima::Decoder<'a>),
    #[cfg(feature = "packed-pcm")]
    Packed(fm1_assets::pcm::Samples<'a>),
    #[cfg(feature = "packed-pcm")]
    Predictive(fm1_assets::pcm::DeltaSamples<'a>),
}

impl<const CHANNELS: usize> Cursor<'_, CHANNELS> {
    /// Skip source frames and consume the next one.
    pub(super) fn nth(&mut self, skip: u32) -> Option<[i16; CHANNELS]> {
        // Encoded and shared PCM sources are currently constructed only for mono clips.
        match self {
            #[cfg(feature = "recording")]
            Self::Shared(frames) => frames
                .nth(usize::try_from(skip).ok()?)
                .map(|s| [s.load(core::sync::atomic::Ordering::Relaxed); CHANNELS]),
            Self::Raw(frames) => frames
                .nth(usize::try_from(skip).unwrap_or(usize::MAX))
                .copied()
                .map(|frame| frame.map(i16::from_le_bytes)),
            #[cfg(feature = "ima-adpcm")]
            Self::Ima(cursor) => cursor.nth(skip).map(|sample| [sample; CHANNELS]),
            #[cfg(feature = "packed-pcm")]
            Self::Packed(cursor) => cursor
                .nth(usize::try_from(skip).ok()?)
                .map(|sample| [sample; CHANNELS]),
            #[cfg(feature = "packed-pcm")]
            Self::Predictive(cursor) => cursor
                .nth(usize::try_from(skip).ok()?)
                .map(|sample| [sample; CHANNELS]),
        }
    }
}
