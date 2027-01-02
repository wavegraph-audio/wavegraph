//! Append-only, normalized stereo PCM shared by playback and analysis.
use alloc::sync::Arc;
use core::{
    fmt,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::{
    io,
    sync::{OnceLock, mpsc},
};

use super::{CHUNK_FRAMES, FRAME_BYTES};
use crate::cursor::{AnalysisCursor, Frame, PcmSource, PcmStep};

/// A sequential source borrowing each published PCM page in place.
#[derive(Debug)]
pub struct ClipPages {
    clip: Arc<Clip>,
    next: usize,
}

impl PcmSource for ClipPages {
    type Error = core::convert::Infallible;

    fn block(&self) -> &[Frame] {
        self.next
            .checked_sub(1)
            .and_then(|n| self.clip.chunk(n))
            .map_or(&[], |bytes| bytes.as_chunks::<FRAME_BYTES>().0)
    }

    fn advance(&mut self) -> Result<PcmStep<()>, Self::Error> {
        // Observe EOF first so a concurrent final append is visible before
        // deciding that the tail is exhausted.
        let complete = self.clip.is_complete();
        if self.clip.chunk(self.next).is_some() {
            self.next = self.next.saturating_add(1);
            Ok(PcmStep::Ready(()))
        } else if complete {
            Ok(PcmStep::End)
        } else {
            Ok(PcmStep::Pending)
        }
    }
}

type Slots = Vec<OnceLock<Vec<u8>>>;
type Directory = [OnceLock<Slots>; usize::BITS as usize];
fn empty_directory() -> Directory {
    [const { OnceLock::new() }; usize::BITS as usize]
}

/// Immutable PCM pages. Growing the directory never moves earlier pages.
/// Readers can borrow them independently without waiting for the producer.
pub struct Clip {
    groups: Directory,
    available: AtomicUsize,
    complete: AtomicBool,
    retirement: Option<mpsc::SyncSender<Directory>>,
}

impl Default for Clip {
    /// An empty, completed clip.
    fn default() -> Self {
        Self {
            groups: empty_directory(),
            available: AtomicUsize::new(0),
            complete: AtomicBool::new(true),
            retirement: None,
        }
    }
}

impl fmt::Debug for Clip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Clip")
            .field("extent", &self.extent())
            .finish_non_exhaustive()
    }
}

/// A coherent snapshot of playable audio at a render-block boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Extent {
    /// Number of frames available from the start of the clip.
    pub frames: usize,
    /// The producer has finished. The frame count is final.
    pub complete: bool,
}

/// Sole writer for a progressive clip. Dropping it publishes end of input.
#[derive(Debug)]
pub struct ClipWriter(Arc<Clip>);

impl ClipWriter {
    /// Publish a page of interleaved stereo PCM16LE without copying it.
    /// The final page may be short. All earlier pages must be full.
    ///
    /// # Errors
    /// Rejects empty, oversized, or unaligned pages, a page after a short tail,
    /// or a frame count that exceeds the address space. Returns an
    /// out-of-memory error if a new directory group cannot be reserved.
    pub fn append(&mut self, pcm: Vec<u8>) -> io::Result<()> {
        let clip = &self.0;
        let frames = pcm.len() / FRAME_BYTES;
        let first = clip.available_frames();
        if !(1..=CHUNK_FRAMES).contains(&frames)
            || !pcm.len().is_multiple_of(FRAME_BYTES)
            || !first.is_multiple_of(CHUNK_FRAMES)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid stereo PCM page",
            ));
        }
        let end = first
            .checked_add(frames)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let (group, slot) = Clip::address(first / CHUNK_FRAMES);
        // A group holds twice as many pages as the previous one. Build
        // it before publication so a reservation failure leaves the
        // directory and all earlier page borrows intact.
        let entry = &clip.groups[group];
        let slots = if let Some(slots) = entry.get() {
            slots
        } else {
            let count = 1_usize << group;
            let mut slots = Vec::new();
            slots
                .try_reserve_exact(count)
                .map_err(|_| io::ErrorKind::OutOfMemory)?;
            slots.resize_with(count, OnceLock::new);
            entry.get_or_init(|| slots)
        };
        slots[slot]
            .set(pcm)
            .map_err(|_| io::Error::other("PCM page already published"))?;
        clip.available.store(end, Ordering::Release);
        Ok(())
    }
}

impl Drop for ClipWriter {
    fn drop(&mut self) {
        self.0.complete.store(true, Ordering::Release);
    }
}

impl Clip {
    /// Start an independent analysis pass over this clip's growing pages.
    #[must_use]
    pub fn cursor(self: &Arc<Self>) -> AnalysisCursor<ClipPages> {
        AnalysisCursor::new(ClipPages {
            clip: self.clone(),
            next: 0,
        })
    }

    /// Create a writer and a shareable read handle for an in-memory PCM source.
    #[must_use]
    pub fn channel() -> (ClipWriter, Arc<Self>) {
        Self::channel_with(None)
    }

    fn channel_with(retirement: Option<mpsc::SyncSender<Directory>>) -> (ClipWriter, Arc<Self>) {
        let clip = Arc::new(Self {
            complete: AtomicBool::new(false),
            retirement,
            groups: empty_directory(),
            available: AtomicUsize::new(0),
        });
        (ClipWriter(clip.clone()), clip)
    }

    #[cfg(feature = "decode")]
    pub(super) fn for_decoder() -> (ClipWriter, Arc<Self>, impl FnOnce() + Send + 'static) {
        let (sender, receiver) = mpsc::sync_channel(1);
        let (writer, clip) = Self::channel_with(Some(sender));
        (writer, clip, move || drop(receiver.recv()))
    }

    /// Whether the producer has finished publishing pages.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.complete.load(Ordering::Acquire)
    }

    /// Number of decoded frames available now.
    #[must_use]
    pub fn available_frames(&self) -> usize {
        self.available.load(Ordering::Acquire)
    }

    /// Observe completion before the frame count so a completed extent includes its tail.
    #[must_use]
    pub fn extent(&self) -> Extent {
        let complete = self.is_complete();
        Extent {
            frames: self.available_frames(),
            complete,
        }
    }

    fn address(index: usize) -> (usize, usize) {
        let one_based = index.saturating_add(1);
        let group = one_based.ilog2() as usize;
        (group, one_based ^ (1_usize << group))
    }

    /// Borrow a published page by index. Each reader can keep its own page cursor.
    #[must_use]
    pub fn chunk(&self, index: usize) -> Option<&[u8]> {
        let (group, slot) = Self::address(index);
        Some(self.groups.get(group)?.get()?.get(slot)?.get()?.as_slice())
    }

    /// Read up to `scratch.len() / FRAME_BYTES` frames starting at `frame`.
    /// A range within one page borrows it directly. A range spanning pages
    /// uses caller-owned scratch. A missing frame ends the read immediately.
    #[must_use]
    pub fn read_frames<'a>(&'a self, frame: usize, scratch: &'a mut [u8]) -> &'a [u8] {
        let index = frame / CHUNK_FRAMES;
        let offset = (frame % CHUNK_FRAMES).saturating_mul(FRAME_BYTES);
        let wanted = scratch.len().saturating_sub(scratch.len() % FRAME_BYTES);
        let Some(first) = self.chunk(index).and_then(|p| p.get(offset..)) else {
            return &[];
        };
        if first.len() >= wanted {
            return &first[..wanted];
        }
        let mut filled = first.len();
        if filled == 0 || self.chunk(index.saturating_add(1)).is_none() {
            return first;
        }
        scratch[..filled].copy_from_slice(first);
        let mut next = index;
        while filled < wanted {
            next = next.saturating_add(1);
            let Some(page) = self.chunk(next) else { break };
            let count = page.len().min(wanted.saturating_sub(filled));
            let end = filled.saturating_add(count);
            scratch[filled..end].copy_from_slice(&page[..count]);
            filled = end;
        }
        &scratch[..filled]
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        if let Some(sender) = &self.retirement {
            // The final reader hands thousands of page allocations back to the decoder.
            let groups = core::mem::replace(&mut self.groups, empty_directory());
            let _ = sender.try_send(groups);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_readers_borrow_pages_and_read_across_boundaries() -> io::Result<()> {
        let (sender, receiver) = mpsc::sync_channel(1);
        let (mut writer, clip) = Clip::channel_with(Some(sender));
        writer.append(vec![7; CHUNK_FRAMES * FRAME_BYTES])?;
        let first = clip.chunk(0).expect("first page");
        for n in 1..10 {
            writer.append(vec![n; CHUNK_FRAMES * FRAME_BYTES])?;
        }
        writer.append(vec![11; FRAME_BYTES])?;
        assert!(writer.append(vec![0; FRAME_BYTES]).is_err());
        drop(writer);
        assert_eq!(
            clip.extent(),
            Extent {
                frames: 10 * CHUNK_FRAMES + 1,
                complete: true
            }
        );
        assert_eq!(first[0], 7);
        let mut scratch = vec![0; (CHUNK_FRAMES + 10) * FRAME_BYTES];
        assert!(core::ptr::eq(
            clip.read_frames(0, &mut scratch[..4]).as_ptr(),
            first.as_ptr()
        ));
        let range = clip.read_frames(9 * CHUNK_FRAMES - 1, &mut scratch);
        assert_eq!(range.len(), (CHUNK_FRAMES + 2) * FRAME_BYTES);
        assert_eq!(range[..4], [8; 4]);
        assert_eq!(range[range.len() - 4..], [11; 4]);
        assert!(clip.read_frames(usize::MAX, &mut scratch).is_empty());
        assert!(matches!(
            receiver.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        drop(clip);
        assert!(receiver.try_recv().is_ok());
        Ok(())
    }
}
