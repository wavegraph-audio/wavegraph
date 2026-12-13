//! Desktop implementation of the transport-independent media catalog records.
use crate::Control;
use alloc::sync::Arc;
use std::io;
use tokio::sync::Semaphore;
use wavegraph_media::{CoverArt, SongLibrary};
use wavegraph_remote::{
    media::{self, Failure, Field, Record, TrackId},
    protocol,
};

#[derive(Debug)]
pub(super) struct Export {
    library: Arc<SongLibrary>,
    workers: Semaphore,
}

impl Export {
    pub(super) fn new(library: Arc<SongLibrary>) -> Self {
        Self {
            library,
            workers: Semaphore::new(2),
        }
    }

    async fn reply(
        &self,
        request: Record<'_>,
        control: &Control,
        cover: &mut Option<(TrackId, Option<CoverArt>)>,
        correlation: u32,
        out: &mut [u8],
    ) -> Result<usize, Failure> {
        let filename;
        let fallback;
        let reply = match media::resolve(&self.library, request)? {
            media::Selection::End => Record::End,
            media::Selection::Read {
                track: id,
                field,
                offset,
                metadata: meta,
            } => {
                let value: &[u8] = match field {
                    Field::Filename => {
                        filename = meta.track.path.to_string_lossy();
                        filename.as_bytes()
                    }
                    Field::Title => meta.track.title.as_bytes(),
                    Field::Artist => meta.track.artist.as_bytes(),
                    Field::Album => meta.track.album.as_bytes(),
                    Field::TitleFromFilename => {
                        fallback = [u8::from(meta.title_from_filename)];
                        &fallback
                    }
                    Field::CoverType | Field::CoverArt => {
                        if cover.as_ref().map(|(track, _)| *track) != Some(id) {
                            let _worker = self.workers.try_acquire().map_err(|_| Failure::Busy)?;
                            let Ok(Some(source)) =
                                self.library.select(self.library.generation(), id.index)
                            else {
                                return Err(Failure::Unavailable);
                            };
                            let image = tokio::task::spawn_blocking(move || {
                                source.read_metadata(true).map(|m| m.cover_art)
                            })
                            .await
                            .map_err(|_| Failure::Unavailable)?
                            .map_err(|_| Failure::Unavailable)?;
                            if image
                                .as_ref()
                                .is_some_and(|v| v.data.len() > media::MAX_COVER)
                            {
                                return Err(Failure::TooLarge);
                            }
                            *cover = Some((id, image));
                        }
                        match cover.as_ref().and_then(|(_, image)| image.as_ref()) {
                            Some(image) if field == Field::CoverType => image.media_type.as_bytes(),
                            Some(image) => &image.data,
                            None => &[],
                        }
                    }
                };
                media::field_chunk(id, field, offset, value)?
            }
            media::Selection::Play { node, source } => {
                let _worker = self.workers.try_acquire().map_err(|_| Failure::Busy)?;
                control
                    .play_media(node, source)
                    .await
                    .map_err(|e| match e.kind() {
                        io::ErrorKind::InvalidInput => Failure::WrongNode,
                        io::ErrorKind::WouldBlock => Failure::Busy,
                        _ => Failure::Unavailable,
                    })?;
                Record::Accepted
            }
        };
        media::encode(correlation, reply, out).map_err(|_| Failure::Invalid)
    }
}

pub(super) async fn response(
    rpc: &super::Rpc,
    bytes: &[u8],
    id: u32,
    cover: &mut Option<(TrackId, Option<CoverArt>)>,
    response: &mut Vec<u8>,
) -> io::Result<()> {
    let mut frame = [0; protocol::MAX_FRAME];
    let mut scratch = [0; protocol::MAX_PAYLOAD];
    let result = match (&rpc.media, media::decode(bytes, &mut scratch)) {
        (_, Err(_)) => Err(Failure::Invalid),
        (None, _) => Err(Failure::Disabled),
        (Some(export), Ok((_, request))) => {
            export
                .reply(request, &rpc.control, cover, id, &mut frame)
                .await
        }
    };
    let size = match result {
        Ok(n) => n,
        Err(e) => media::encode(id, Record::Error(e), &mut frame).map_err(io::Error::other)?,
    };
    super::append_frame(response, &frame[..size])
}
