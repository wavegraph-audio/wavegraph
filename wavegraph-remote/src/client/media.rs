use super::{Client, Transport, deadline, invalid, invalid_protocol};
use crate::{
    media::{self, Failure, Field, Record, TrackId},
    protocol,
};
use core::time::Duration;
use std::{io, time::Instant};
use wavegraph_media::{CoverArt, Track, TrackMetadata};

impl<T: Transport> Client<T> {
    /// Request a media operation and read its immediate status.
    /// # Errors
    /// Reports rejection, an unsupported peer, invalid status, or timeout.
    pub fn media_action(&mut self, action: media::Action, timeout: Duration) -> io::Result<String> {
        let until = deadline(timeout)?;
        let mut frame = [0; protocol::MAX_FRAME];
        let n = action
            .encode(self.next_request(), &mut frame)
            .map_err(invalid_protocol)?;
        self.transport.send(&frame[..n])?;
        let reply = self.receive_reply(until)?;
        let mut scratch = [0; protocol::MAX_PAYLOAD];
        match protocol::decode_record(&reply, &mut scratch).map_err(invalid_protocol)? {
            (_, 26, bytes) => utf8(bytes.to_vec()),
            (_, 24, _) => match media::decode(&reply, &mut scratch).map_err(invalid_protocol)? {
                (_, Record::Error(reason)) => Err(rejection(reason)),
                _ => Err(invalid("invalid media response")),
            },
            _ => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    /// Read one library-relative filename. Start with [`TrackId::FIRST`] and use
    /// [`TrackId::next`] on each returned ID until the endpoint returns `None`.
    ///
    /// # Errors
    /// Reports an unexported or changed catalog, timeout, or invalid response.
    pub fn library_entry(
        &mut self,
        id: TrackId,
        timeout: Duration,
    ) -> io::Result<Option<(TrackId, String)>> {
        self.read_field(id, Field::Filename, deadline(timeout)?)?
            .map(|(id, data)| Ok((id, utf8(data)?)))
            .transpose()
    }

    /// Fetch normalized tags, optionally including the original embedded picture.
    /// The returned path is a display name relative to the target's library.
    ///
    /// # Errors
    /// Reports unknown or stale IDs, oversized fields, timeout or invalid metadata.
    pub fn track_metadata(
        &mut self,
        id: TrackId,
        include_art: bool,
        timeout: Duration,
    ) -> io::Result<TrackMetadata> {
        if id.catalog == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let until = deadline(timeout)?;
        let mut read = |field| {
            self.read_field(id, field, until)?
                .map(|(_, bytes)| bytes)
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        };
        let track = Track {
            path: utf8(read(Field::Filename)?)?.into(),
            title: utf8(read(Field::Title)?)?,
            artist: utf8(read(Field::Artist)?)?,
            album: utf8(read(Field::Album)?)?,
        };
        let fallback = match read(Field::TitleFromFilename)?.as_slice() {
            [0] => false,
            [1] => true,
            _ => return Err(invalid("invalid title source")),
        };
        let cover = if include_art {
            let media_type = utf8(read(Field::CoverType)?)?;
            let data = read(Field::CoverArt)?;
            (!data.is_empty()).then_some(CoverArt { media_type, data })
        } else {
            None
        };
        Ok(TrackMetadata::new(track, fallback, cover))
    }

    /// Ask the target to play a mounted recording on a media node.
    ///
    /// # Errors
    /// Reports unsupported nodes, stale selections, decode or transport errors.
    pub fn play_media(&mut self, id: TrackId, node: u8, timeout: Duration) -> io::Result<()> {
        let mut scratch = [0; protocol::MAX_PAYLOAD];
        match self.media_record(
            Record::Play { track: id, node },
            deadline(timeout)?,
            &mut scratch,
        )? {
            Record::Accepted => Ok(()),
            _ => Err(invalid("expected media playback acknowledgment")),
        }
    }

    fn read_field(
        &mut self,
        mut id: TrackId,
        field: Field,
        until: Instant,
    ) -> io::Result<Option<(TrackId, Vec<u8>)>> {
        let mut result = Vec::new();
        let mut scratch = [0; protocol::MAX_PAYLOAD];
        loop {
            let offset = u32::try_from(result.len()).map_err(io::Error::other)?;
            match self.media_record(
                Record::Read {
                    track: id,
                    field,
                    offset,
                },
                until,
                &mut scratch,
            )? {
                Record::End if offset == 0 => return Ok(None),
                Record::Data {
                    track: reply,
                    field: part,
                    offset: start,
                    more,
                    bytes,
                } if reply.index == id.index
                    && (id.catalog == 0 || id == reply)
                    && part == field
                    && start == offset
                    && result.len().saturating_add(bytes.len()) <= field.limit() =>
                {
                    result.extend_from_slice(bytes);
                    id = reply;
                    if !more {
                        return Ok(Some((id, result)));
                    }
                }
                _ => return Err(invalid("invalid or reordered media field")),
            }
        }
    }

    fn media_record<'a>(
        &mut self,
        command: Record<'_>,
        until: Instant,
        scratch: &'a mut [u8],
    ) -> io::Result<Record<'a>> {
        if Instant::now() >= until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let mut frame = [0; protocol::MAX_FRAME];
        let n =
            media::encode(self.next_request(), command, &mut frame).map_err(invalid_protocol)?;
        self.transport.send(&frame[..n])?;
        let bytes = self.receive_reply(until)?;
        if !media::is_media(&bytes) {
            return match protocol::decode(&bytes, &mut [0; protocol::MAX_PAYLOAD]) {
                Ok((_, protocol::Message::Error(protocol::ErrorCode::Unsupported))) => {
                    Err(io::ErrorKind::Unsupported.into())
                }
                _ => Err(invalid("unexpected media response")),
            };
        }
        let (_, reply) = media::decode(&bytes, scratch).map_err(invalid_protocol)?;
        match reply {
            Record::Error(reason) => Err(rejection(reason)),
            _ => Ok(reply),
        }
    }
}

fn utf8(bytes: Vec<u8>) -> io::Result<String> {
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn rejection(reason: Failure) -> io::Error {
    let (kind, message) = match reason {
        Failure::Disabled => (
            io::ErrorKind::Unsupported,
            "requested library, MIDI output, or recording directory is not enabled",
        ),
        Failure::Stale => (
            io::ErrorKind::NotFound,
            "library changed; list its tracks again",
        ),
        Failure::Unavailable => (
            io::ErrorKind::NotFound,
            "media unavailable. Check the host log and file format",
        ),
        Failure::WrongNode => (
            io::ErrorKind::InvalidInput,
            "selected node cannot play media",
        ),
        Failure::Busy => (io::ErrorKind::WouldBlock, "media player busy"),
        Failure::Invalid => (io::ErrorKind::InvalidInput, "invalid media request"),
        Failure::TooLarge => (
            io::ErrorKind::InvalidData,
            "media metadata exceeds field limit",
        ),
    };
    io::Error::new(kind, message)
}
