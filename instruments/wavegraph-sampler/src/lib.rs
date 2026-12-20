#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod pitched;
#[cfg(feature = "stereo")]
mod stretch;
#[cfg(feature = "ui")]
mod ui;

#[cfg(feature = "stereo")]
pub use stretch::StereoStretcher;

pub use pitched::{
    ChannelClip, ChannelSampler, Clip, FULL_SLICES, POLYPHONY, PitchedMessage, PitchedSampler,
    Playback, PlaybackMode, Slice, SliceTrims, Timbre,
};
#[cfg(feature = "stereo")]
pub use pitched::{StereoClip, StereoPitchedSampler};

#[cfg(feature = "stereo")]
pub use wavegraph_voices::pcm::StereoOneShot as StereoSampler;
pub use wavegraph_voices::pcm::{Message, OneShot as Sampler};
