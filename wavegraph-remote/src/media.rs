//! Browse an endpoint-owned song library and play one of its entries on a graph node.
//! The target assigns a fresh nonzero catalog ID when it mounts a library. A client
//! starts with [`TrackId::FIRST`] and echoes the returned catalog for subsequent reads
//! and playback. Records contain no caller-supplied filenames or file content.
mod action;
pub use action::{Action, report};
#[cfg(feature = "library")]
mod catalog;
use crate::protocol::{self, ProtocolError};
#[cfg(feature = "library")]
pub use catalog::{Selection, resolve};
use core::{fmt, str::FromStr};

/// A track index in one particular library snapshot. These IDs are public selectors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrackId {
    /// Mount or snapshot generation. Zero requests the current catalog's first entry.
    pub catalog: u64,
    /// Zero-based index in this snapshot.
    pub index: u32,
}

impl TrackId {
    /// Begin enumeration of the current catalog.
    pub const FIRST: Self = Self {
        catalog: 0,
        index: 0,
    };

    /// Index of the following entry in the same catalog.
    #[must_use]
    pub fn next(self) -> Option<Self> {
        Some(Self {
            index: self.index.checked_add(1)?,
            ..self
        })
    }
}

impl fmt::Display for TrackId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:x}-{}", self.catalog, self.index)
    }
}

impl FromStr for TrackId {
    type Err = ProtocolError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (catalog, index) = value.split_once('-').ok_or(ProtocolError::Value)?;
        let id = Self {
            catalog: u64::from_str_radix(catalog, 16).map_err(|_| ProtocolError::Value)?,
            index: index.parse().map_err(|_| ProtocolError::Value)?,
        };
        if id.catalog == 0 {
            return Err(ProtocolError::Value);
        }
        Ok(id)
    }
}

/// A field of the selected recording's metadata. Text is UTF-8.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Field {
    /// Name in the library, including any subdirectory.
    Filename = 0,
    /// Normalized track title.
    Title = 1,
    /// Normalized artist, or empty.
    Artist = 2,
    /// Normalized album, or empty.
    Album = 3,
    /// One byte, one when the decoder supplied the filename stem as the title.
    TitleFromFilename = 4,
    /// Embedded cover's media type, or empty when absent.
    CoverType = 5,
    /// Original embedded cover bytes, or empty when absent.
    CoverArt = 6,
}

/// Why an endpoint rejected a browse or play request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Failure {
    /// The target has no exported library.
    Disabled = 1,
    /// The catalog changed, for example after swapping cards.
    Stale = 2,
    /// The entry is missing or its audio cannot be opened or decoded.
    Unavailable = 3,
    /// The selected graph node cannot play media.
    WrongNode = 4,
    /// The target is processing another request.
    Busy = 5,
    /// Malformed request or invalid text offset.
    Invalid = 6,
    /// The requested field exceeds the protocol limit.
    TooLarge = 7,
}

/// Maximum bytes in a display tag or library filename.
pub const MAX_TEXT: usize = 64 * 1024;
/// Maximum size of an optional embedded cover image.
pub const MAX_COVER: usize = 8 * 1024 * 1024;
const HEADER: usize = 18;
/// Maximum bytes of metadata in one reply.
pub const CHUNK: usize = protocol::MAX_PAYLOAD - HEADER;

/// One bounded MIDI SysEx record. All storage is supplied by the caller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Record<'a> {
    /// Read one field starting at a byte offset.
    Read {
        /// Recording in the exported library.
        track: TrackId,
        /// Field to read.
        field: Field,
        /// Starting byte offset.
        offset: u32,
    },
    /// Field bytes and whether a following chunk exists.
    Data {
        /// Recording in the exported library, including the current generation.
        track: TrackId,
        /// Returned field.
        field: Field,
        /// Starting byte offset.
        offset: u32,
        /// Another chunk follows these bytes.
        more: bool,
        /// Binary data, or a fragment of UTF-8 text.
        bytes: &'a [u8],
    },
    /// Requested index is past the last entry.
    End,
    /// Play the selected file on the target node.
    Play {
        /// Recording to start from the beginning.
        track: TrackId,
        /// Target graph node ID.
        node: u8,
    },
    /// The first page is playable and playback has been queued on the target.
    Accepted,
    /// The target rejected the request.
    Error(Failure),
}

/// Build a bounded field response in place, including an empty field.
/// # Errors
/// Rejects an invalid starting offset or an oversized field.
pub fn field_chunk(
    id: TrackId,
    field: Field,
    offset: u32,
    value: &[u8],
) -> Result<Record<'_>, Failure> {
    if value.len() > field.limit() {
        return Err(Failure::TooLarge);
    }
    let start = usize::try_from(offset).map_err(|_| Failure::Invalid)?;
    let bytes = value.get(start..).ok_or(Failure::Invalid)?;
    let n = bytes.len().min(CHUNK);
    Ok(Record::Data {
        track: id,
        field,
        offset,
        more: n < bytes.len(),
        bytes: &bytes[..n],
    })
}

impl Field {
    /// Maximum field length in bytes on this protocol version.
    #[must_use]
    pub const fn limit(self) -> usize {
        match self {
            Self::CoverArt => MAX_COVER,
            Self::TitleFromFilename => 1,
            _ => MAX_TEXT,
        }
    }
}

/// Whether this message belongs to the media catalog protocol.
#[must_use]
pub fn is_media(bytes: &[u8]) -> bool {
    protocol::is_remote(bytes) && matches!(bytes.get(5), Some(19..=24))
}

/// Encode one record into a complete MIDI message.
/// # Errors
/// Reports invalid fields, oversized chunks or insufficient output space.
pub fn encode(request: u32, record: Record<'_>, out: &mut [u8]) -> Result<usize, ProtocolError> {
    let mut data = [0; protocol::MAX_PAYLOAD];
    let (kind, len) = match record {
        Record::Read {
            track: id,
            field,
            offset,
        }
        | Record::Data {
            track: id,
            field,
            offset,
            ..
        } => {
            if id.catalog == 0 && (id.index != 0 || offset != 0) {
                return Err(ProtocolError::Value);
            }
            data[..8].copy_from_slice(&id.catalog.to_le_bytes());
            data[8..12].copy_from_slice(&id.index.to_le_bytes());
            data[12] = field as u8;
            data[13..17].copy_from_slice(&offset.to_le_bytes());
            if let Record::Data { more, bytes, .. } = record {
                if bytes.len() > CHUNK || (more && bytes.is_empty()) || id.catalog == 0 {
                    return Err(ProtocolError::Value);
                }
                data[17] = u8::from(more);
                let end = HEADER.saturating_add(bytes.len());
                data[HEADER..end].copy_from_slice(bytes);
                (20, end)
            } else {
                (19, 17)
            }
        }
        Record::End => (21, 0),
        Record::Play { track: id, node } => {
            if id.catalog == 0 {
                return Err(ProtocolError::Value);
            }
            data[..8].copy_from_slice(&id.catalog.to_le_bytes());
            data[8..12].copy_from_slice(&id.index.to_le_bytes());
            data[12] = node;
            (22, 13)
        }
        Record::Accepted => (23, 0),
        Record::Error(error) => {
            data[0] = error as u8;
            (24, 1)
        }
    };
    protocol::encode_record(request, kind, &data[..len], out)
}

/// Decode a record into caller-owned storage.
/// # Errors
/// Rejects malformed, oversized or unknown records.
pub fn decode<'a>(frame: &[u8], scratch: &'a mut [u8]) -> Result<(u32, Record<'a>), ProtocolError> {
    let (request, kind, data) = protocol::decode_record(frame, scratch)?;
    let id = || -> Result<TrackId, ProtocolError> {
        Ok(TrackId {
            catalog: u64::from_le_bytes(
                data.get(..8)
                    .and_then(|v| v.try_into().ok())
                    .ok_or(ProtocolError::Frame)?,
            ),
            index: u32::from_le_bytes(
                data.get(8..12)
                    .and_then(|v| v.try_into().ok())
                    .ok_or(ProtocolError::Frame)?,
            ),
        })
    };
    let record = match (kind, data) {
        (19, [.., field, a, b, c, d]) if data.len() == 17 => {
            let id = id()?;
            let offset = u32::from_le_bytes([*a, *b, *c, *d]);
            if id.catalog == 0 && (id.index != 0 || offset != 0) {
                return Err(ProtocolError::Value);
            }
            Record::Read {
                track: id,
                field: decode_field(*field)?,
                offset,
            }
        }
        (20, data) if data.len() >= HEADER => {
            let id = id()?;
            let bytes = &data[HEADER..];
            if data[17] > 1 || (data[17] == 1 && bytes.is_empty()) || id.catalog == 0 {
                return Err(ProtocolError::Value);
            }
            Record::Data {
                track: id,
                field: decode_field(data[12])?,
                offset: u32::from_le_bytes([data[13], data[14], data[15], data[16]]),
                more: data[17] == 1,
                bytes,
            }
        }
        (21, []) => Record::End,
        (22, [.., node]) if data.len() == 13 => {
            let track = id()?;
            if track.catalog == 0 {
                return Err(ProtocolError::Value);
            }
            Record::Play { track, node: *node }
        }
        (23, []) => Record::Accepted,
        (24, [code]) => Record::Error(match code {
            1 => Failure::Disabled,
            2 => Failure::Stale,
            3 => Failure::Unavailable,
            4 => Failure::WrongNode,
            5 => Failure::Busy,
            6 => Failure::Invalid,
            7 => Failure::TooLarge,
            _ => return Err(ProtocolError::Value),
        }),
        _ => return Err(ProtocolError::Frame),
    };
    Ok((request, record))
}

fn decode_field(byte: u8) -> Result<Field, ProtocolError> {
    match byte {
        0 => Ok(Field::Filename),
        1 => Ok(Field::Title),
        2 => Ok(Field::Artist),
        3 => Ok(Field::Album),
        4 => Ok(Field::TitleFromFilename),
        5 => Ok(Field::CoverType),
        6 => Ok(Field::CoverArt),
        _ => Err(ProtocolError::Value),
    }
}
