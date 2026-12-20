//! Factory MIDI clips for WaveGraph instruments. Each instrument feature enables sixteen slots.
//! The `acid-rack` feature selects both 303 lines and both drum kits. The `all-banks`
//! feature selects the complete catalog. Clips borrow their events directly from the image.
//! Enable `phrases` to turn a clip into an owned phrase before playback.
#![no_std]

pub mod bank;
mod catalog;
#[cfg(any(feature = "all-banks", feature = "bank-sync"))]
pub mod factory;
mod format;
#[cfg(test)]
mod tests;

pub use catalog::{Bank, FACTORY_BANKS};
pub use format::{SLOTS, TICKS_PER_BAR, TICKS_PER_BEAT};
use wavegraph_core::midi::MidiMessage;
#[cfg(feature = "phrases")]
use wavegraph_sequencer::{Phrase, PhraseError, clip};

/// Display names of the factory slots, in playback order.
pub const SLOT_NAMES: [&str; SLOTS] = [
    "Acid Groove",
    "Undertow",
    "Jack Track",
    "Negative Space",
    "Acid Trip – Pulse",
    "Acid Trip – Full Kit",
    "Acid Trip – Break",
    "Devil Fish",
    "Cold Start",
    "Fourth Floor",
    "Half Step",
    "Snare Pressure",
    "Ride In",
    "Side Street",
    "Back Room",
    "Last Train",
];

/// Credits and license for the AfterBirth arrangements in the factory clips.
pub const NOTICE: &str = include_str!("../midi/NOTICE.txt");

#[cfg(not(feature = "all-banks"))]
const IMAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/patterns.bin"));
#[cfg(feature = "all-banks")]
const IMAGE: &[u8] = factory::IMAGE;
#[cfg(feature = "all-banks")]
const _: () = assert!(Bank::ALL.len() == FACTORY_BANKS.len());

impl Bank {
    /// Factory track order for the two acid bass lines and two rhythm machines.
    #[cfg(feature = "acid-rack")]
    pub const ACID_RACK: [Self; 4] = [Self::Tb303Low, Self::Tb303High, Self::Tr808, Self::Tr909];

    /// Read a zero-based slot, including its original note-offs and controller changes.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Only compiled bank indices and slots below SLOTS reach the lookup."
    )]
    pub fn clip(self, slot: usize) -> Option<Clip<'static>> {
        if slot >= SLOTS {
            return None;
        }
        Clip::read(IMAGE, self as usize * SLOTS + slot)
    }
}

/// One timestamped MIDI message in the four-byte WGS1 representation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Event([u8; 4]);

impl Event {
    /// Encode a clip event. Reject invalid MIDI data or a tick outside
    /// WGS1's 12-bit field. Playback assigns the MIDI channel.
    #[must_use]
    pub const fn new(tick: u16, message: MidiMessage) -> Option<Self> {
        if tick > 0x0fff {
            return None;
        }
        let Some([status, key, value]) = message.encode(0) else {
            return None;
        };
        // The low nibble stores the message kind in place of the four
        // channel bits. The remaining twelve bits hold the clip tick.
        let [lo, hi] = (tick << 4).to_le_bytes();
        Some(Self([lo | (status >> 4), hi, key, value]))
    }

    /// Tick relative to the beginning of the clip.
    #[must_use]
    pub const fn tick(self) -> u16 {
        u16::from_le_bytes([self.0[0], self.0[1]]) >> 4
    }

    const fn decode(self) -> Option<MidiMessage> {
        MidiMessage::decode([(self.0[0] & 15) << 4, self.0[2], self.0[3]])
    }

    /// Note or control-change message at this tick.
    #[must_use]
    #[expect(
        clippy::missing_panics_doc,
        reason = "Only validated events can be obtained from a clip."
    )]
    pub const fn message(self) -> MidiMessage {
        self.decode().expect("validated WGS1 event")
    }
}

/// Borrowed pitches and timed events for one factory clip.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Clip<'a> {
    /// Length in 4/4 bars.
    pub bars: u8,
    /// Unique note-on pitches in descending order in the factory MIDI.
    pub pitches: &'a [u8],
    /// Events in playback order, including simultaneous messages and boundary note-offs.
    pub events: &'a [Event],
}

impl<'a> Clip<'a> {
    /// Read a flat directory entry from a WGS1 image, which may have a saved-edit tail.
    /// Returns `None` for an invalid entry, event or index.
    #[must_use]
    pub fn read(image: &'a [u8], index: usize) -> Option<Self> {
        let header = image.strip_prefix(b"WGS1")?;
        let base = image.get(..word(header)?)?;
        let directory_end = word(base.get(6..)?)?;
        let (offsets, rem) = base.get(6..directory_end)?.as_chunks::<2>();
        if !rem.is_empty() {
            return None;
        }
        let (first, next) = offsets.get(index..)?.split_first()?;
        let start = usize::from(u16::from_le_bytes(*first));
        if start < directory_end {
            return None;
        }
        let end = next
            .first()
            .map_or(base.len(), |n| usize::from(u16::from_le_bytes(*n)));
        let (header, bytes) = base.get(start..end)?.split_first_chunk::<4>()?;
        let &[bars @ 1..=4, pitch_count, lo, hi] = header else {
            return None;
        };
        let (pitches, records) = bytes.split_at_checked(usize::from(pitch_count))?;
        let (events, rem) = records.as_chunks::<4>();
        if !rem.is_empty()
            || events.len() != usize::from(u16::from_le_bytes([lo, hi]))
            || pitches.iter().any(|&p| p > 127)
        {
            return None;
        }
        // SAFETY: Event is transparent over [u8; 4], with the same size, alignment and valid bits.
        let events =
            unsafe { core::slice::from_raw_parts(events.as_ptr().cast::<Event>(), events.len()) };
        let clip = Self {
            bars,
            pitches,
            events,
        };
        let mut last = 0;
        for &event in events {
            let tick = event.tick();
            if event.decode().is_none() || tick < last || tick > clip.length() {
                return None;
            }
            last = tick;
        }
        Some(clip)
    }

    /// Clip length in factory ticks.
    #[must_use]
    pub const fn length(&self) -> u16 {
        self.bars as u16 * TICKS_PER_BAR
    }

    /// Import the complete clip into an owned phrase with the `phrases` feature.
    ///
    /// The declared bar count preserves trailing rests. Passing the original
    /// events in order keeps drum flams, controller changes, and note releases
    /// on the final boundary. This allocates, so call it outside the audio thread.
    ///
    /// # Errors
    /// Returns [`PhraseError`] if the clip has invalid timing or its note
    /// events cannot be paired into positive durations.
    #[cfg(feature = "phrases")]
    pub fn to_phrase(self) -> Result<Phrase, PhraseError> {
        const _: () = assert!(TICKS_PER_BEAT == wavegraph_sequencer::TICKS_PER_BEAT);
        let events = self.events.iter().map(|event| clip::Event {
            tick: event.tick(),
            message: event.message(),
        });
        Phrase::from_clip(self.length(), events)
    }
}

fn word(bytes: &[u8]) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(*bytes.first_chunk()?)))
}
