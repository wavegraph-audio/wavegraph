//! One cancellable file decode with any number of independent PCM readers.
use super::{Clip, ClipWriter, Track, TrackMetadata, TrackSource, track::open_track};
use alloc::sync::{Arc, Weak};
use std::{io, path::PathBuf, sync::OnceLock, thread};

/// Messages from a single decoder worker, delivered in publication order.
#[derive(Debug)]
#[non_exhaustive]
pub enum LoadEvent {
    /// Emitted once after the file opens successfully and before any PCM pages.
    /// The recipient owns the bundle and can pass it to another thread.
    Metadata(TrackMetadata),
    /// Another page of PCM is available from the clip.
    PageReady,
    /// The decoder stopped. Its final extent and any load error are now visible.
    Finished,
}

/// A single progressive file load. Cloning its `Arc` shares decoding and metadata.
/// Dropping the last load cancels further reads. Existing [`Clip`] readers can
/// still play the published prefix, and will observe completion.
#[derive(Debug)]
pub struct Load {
    clip: Arc<Clip>,
    header: OnceLock<(Track, Option<usize>)>,
    source: OnceLock<std::fs::Metadata>,
    error: OnceLock<String>,
}

impl Load {
    fn new(clip: Arc<Clip>) -> Arc<Self> {
        Arc::new(Self {
            clip,
            header: OnceLock::new(),
            source: OnceLock::new(),
            error: OnceLock::new(),
        })
    }

    /// Start opening and decoding an audio file on a worker and return immediately.
    ///
    /// # Errors
    /// Reports failure to start the worker. File and decoder failures appear in [`Self::error`].
    pub fn open(path: impl Into<PathBuf>) -> io::Result<Arc<Self>> {
        Self::open_with_notify(path, || {})
    }

    /// As [`Self::open`], waking readers after each published page and on completion.
    /// The callback runs on the decoder worker. Use a nonblocking notification
    /// (e.g. `try_send` into a one-slot channel) and run analysis on other threads.
    /// Pages published before a reader starts remain available to it.
    ///
    /// # Errors
    /// Returns an error if the decoder thread cannot start.
    pub fn open_with_notify(
        path: impl Into<PathBuf>,
        notify: impl Fn() + Send + 'static,
    ) -> io::Result<Arc<Self>> {
        Self::start(TrackSource::local(path), false, move |event| {
            if matches!(event, LoadEvent::PageReady | LoadEvent::Finished) {
                notify();
            }
        })
    }

    /// Open a file and receive its metadata, PCM publication and completion events.
    /// The callback runs on the decoder worker. Hand off expensive work such as
    /// image decoding to another thread. A file that fails to open only emits
    /// [`LoadEvent::Finished`].
    ///
    /// # Errors
    /// Reports failure to start the worker.
    pub fn open_with_events(
        path: impl Into<PathBuf>,
        notify: impl FnMut(LoadEvent) + Send + 'static,
    ) -> io::Result<Arc<Self>> {
        Self::start(TrackSource::local(path), true, notify)
    }

    /// Decode a selected source on a worker, optionally publishing cover art.
    /// A library source retains its directory handle through the actual open.
    ///
    /// # Errors
    /// Reports failure to start the worker. Later errors are available via [`Self::error`].
    pub fn start(
        source: TrackSource,
        include_art: bool,
        mut notify: impl FnMut(LoadEvent) + Send + 'static,
    ) -> io::Result<Arc<Self>> {
        let (mut writer, clip, retire) = Clip::for_decoder();
        let load = Self::new(clip);
        let owner = Arc::downgrade(&load);
        thread::Builder::new()
            .name("wavegraph media decoder".into())
            .spawn(move || {
                if owner.strong_count() != 0 {
                    let result = open_track(&source, include_art).and_then(
                        |(metadata, mut reader, stat)| {
                            if let Some(load) = owner.upgrade() {
                                let _ = load.source.set(stat);
                            }
                            publish(
                                &owner,
                                &mut writer,
                                metadata,
                                reader.estimated_frames(),
                                &mut notify,
                                || reader.next_chunk(),
                            )
                        },
                    );
                    if let Some(load) = owner.upgrade() {
                        match result {
                            Err(error) => {
                                let _ = load.error.set(error.to_string());
                            }
                            Ok(()) if load.clip.available_frames() == 0 => {
                                let _ = load.error.set("track contains no audio frames".into());
                            }
                            Ok(()) => {}
                        }
                    }
                }
                drop(writer);
                notify(LoadEvent::Finished);
                drop(notify);
                // Release the final page directory here, even if the last reader was the audio thread.
                retire();
            })?;
        Ok(load)
    }

    /// Read handle for the growing clip. Cloning this handle pins its PCM.
    #[must_use]
    pub fn clip(&self) -> &Arc<Clip> {
        &self.clip
    }

    /// Metadata of the file handle passed to the decoder.
    #[must_use]
    pub fn source_metadata(&self) -> Option<&std::fs::Metadata> {
        self.source.get()
    }

    /// Display metadata once the first page is playable.
    #[must_use]
    pub fn ready(&self) -> Option<&Track> {
        if self.clip.available_frames() == 0 {
            return None;
        }
        self.header.get().map(|(track, _)| track)
    }

    /// Duration from the file header, when available. It can be approximate.
    #[must_use]
    pub fn estimated_frames(&self) -> Option<usize> {
        self.header.get().and_then(|(_, frames)| *frames)
    }

    /// Best current duration for a display, or the exact frame count at completion.
    #[must_use]
    pub fn frames(&self) -> usize {
        let extent = self.clip.extent();
        if extent.complete {
            extent.frames
        } else {
            self.estimated_frames().unwrap_or(0).max(extent.frames)
        }
    }

    /// File or decoder error, including an empty recording. Published PCM remains readable.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.get().map(String::as_str)
    }
}

fn publish(
    owner: &Weak<Load>,
    writer: &mut ClipWriter,
    metadata: TrackMetadata,
    estimate: Option<usize>,
    notify: &mut impl FnMut(LoadEvent),
    mut next: impl FnMut() -> io::Result<Option<Vec<u8>>>,
) -> io::Result<()> {
    if let Some(load) = owner.upgrade() {
        let _ = load.header.set((metadata.track.clone(), estimate));
        notify(LoadEvent::Metadata(metadata));
    }
    while owner.strong_count() != 0 {
        let Some(page) = next()? else { break };
        if owner.strong_count() == 0 {
            break;
        }
        writer.append(page)?;
        notify(LoadEvent::PageReady);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CHUNK_FRAMES;
    use core::time::Duration;
    use std::sync::mpsc;

    #[test]
    fn first_page_is_playable_while_the_next_read_is_blocked() {
        let (mut writer, clip) = Clip::channel();
        let load = Load::new(clip.clone());
        let owner = Arc::downgrade(&load);
        let (wake, ready) = mpsc::sync_channel(1);
        let (resume, gate) = mpsc::channel();
        let worker = thread::spawn(move || {
            let track = Track {
                path: "set.mp3".into(),
                title: "Set".into(),
                artist: String::new(),
                album: String::new(),
            };
            let mut pages = [vec![7; CHUNK_FRAMES * 4], vec![11; 4]].into_iter();
            publish(
                &owner,
                &mut writer,
                TrackMetadata::new(track, false, None),
                Some(100_000),
                &mut |event| {
                    if matches!(event, LoadEvent::PageReady) {
                        let _ = wake.try_send(());
                    }
                },
                || {
                    if pages.len() == 1 {
                        gate.recv_timeout(Duration::from_secs(5)).expect("resume");
                    }
                    Ok(pages.next())
                },
            )
            .expect("decode");
        });
        ready
            .recv_timeout(Duration::from_secs(5))
            .expect("first page");
        assert_eq!(load.ready().expect("playable").title, "Set");
        assert_eq!(clip.chunk(0).expect("PCM")[0], 7);
        assert_eq!(load.frames(), 100_000);
        assert!(!clip.is_complete());
        resume.send(()).expect("resume");
        worker.join().expect("decode worker");
        assert_eq!(load.frames(), CHUNK_FRAMES + 1);
    }
}
