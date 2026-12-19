//! Recording and rescan requests. Kinds 25 and 26 extend the media
//! namespace without changing any existing record or its wire encoding.
use super::TrackId;
use crate::protocol::{self, ProtocolError};

/// Host operation. No request can supply a filename or sample bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Action {
    /// Re-enumerate the open directories and retire the old IDs.
    Rescan,
    /// Start recording the graph master.
    Record,
    /// Finalize a manually started recording.
    Finish,
    /// Query the current or last recording and MIDI playback.
    Status,
    /// Record one pass through an external instrument.
    Take {
        /// Mounted MIDI file.
        track: TrackId,
        /// External instrument node.
        node: u8,
    },
}

impl Action {
    /// Does the remote header identify an action request?
    #[must_use]
    pub fn is_request(frame: &[u8]) -> bool {
        protocol::is_remote(frame) && frame.get(5) == Some(&25)
    }

    /// Encode a bounded request with a correlation ID.
    /// # Errors
    /// Reports a short buffer or invalid track.
    pub fn encode(self, id: u32, out: &mut [u8]) -> Result<usize, ProtocolError> {
        let mut payload = [0; 14];
        payload[0] = match self {
            Self::Rescan => 1,
            Self::Record => 2,
            Self::Finish => 3,
            Self::Status => 4,
            Self::Take { track, node } => {
                if track.catalog == 0 {
                    return Err(ProtocolError::Value);
                }
                payload[1..9].copy_from_slice(&track.catalog.to_le_bytes());
                payload[9..13].copy_from_slice(&track.index.to_le_bytes());
                payload[13] = node;
                5
            }
        };
        let len = if payload[0] == 5 { 14 } else { 1 };
        protocol::encode_record(id, 25, &payload[..len], out)
    }

    /// Decode an entire recording request.
    /// # Errors
    /// Rejects malformed records, invalid IDs, and trailing data.
    pub fn decode(frame: &[u8]) -> Result<(u32, Self), ProtocolError> {
        let mut data = [0; 14];
        let (id, kind, bytes) = protocol::decode_record(frame, &mut data)?;
        let op = match (kind, bytes) {
            (25, [1]) => Self::Rescan,
            (25, [2]) => Self::Record,
            (25, [3]) => Self::Finish,
            (25, [4]) => Self::Status,
            (25, [5, .., node]) if bytes.len() == 14 => {
                let catalog =
                    u64::from_le_bytes(bytes[1..9].try_into().map_err(|_| ProtocolError::Frame)?);
                if catalog == 0 {
                    return Err(ProtocolError::Value);
                }
                let index =
                    u32::from_le_bytes(bytes[9..13].try_into().map_err(|_| ProtocolError::Frame)?);
                Self::Take {
                    track: TrackId { catalog, index },
                    node: *node,
                }
            }
            _ => return Err(ProtocolError::Frame),
        };
        Ok((id, op))
    }
}

/// Send a bounded UTF-8 status with no host directory paths.
/// # Errors
/// Reports insufficient frame space or oversized text.
pub fn report(id: u32, message: &str, out: &mut [u8]) -> Result<usize, ProtocolError> {
    protocol::encode_record(id, 26, message.as_bytes(), out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn take_requires_a_real_catalog_and_round_trips_high_bits() {
        let mut out = [0; protocol::MAX_FRAME];
        for action in [
            Action::Rescan,
            Action::Record,
            Action::Finish,
            Action::Status,
            Action::Take {
                track: TrackId {
                    catalog: u64::MAX,
                    index: u32::MAX,
                },
                node: 255,
            },
        ] {
            let size = action.encode(100, &mut out).expect("valid");
            assert_eq!(Action::decode(&out[..size]), Ok((100, action)));
            assert!(Action::decode(&out[..size.saturating_sub(1)]).is_err());
        }
        assert!(
            Action::Take {
                track: TrackId::FIRST,
                node: 0
            }
            .encode(1, &mut out)
            .is_err()
        );
    }
}
