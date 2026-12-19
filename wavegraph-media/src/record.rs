//! Capture submitted stereo Q23 blocks to a new 24-bit PCM WAVE file.
//!
//! A player owns the only producer. The writer thread drains a bounded
//! queue and finalizes both RIFF lengths before reporting success. A slow
//! disk fails the take rather than silently shortening the performance.

use alloc::sync::{Arc, Weak};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use core::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    fs::File,
    io::{self, BufWriter, Seek, Write},
    path::Path,
    thread::{self, JoinHandle},
    time::SystemTime,
};

/// A directory authorized for creating fresh recordings only.
#[derive(Clone, Debug)]
pub struct Recordings(pub(crate) Arc<Dir>);

impl Recordings {
    /// Open an existing host-selected recording directory once.
    /// # Errors
    /// Returns the directory open error.
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self(Arc::new(Dir::open_ambient_dir(
            path,
            ambient_authority(),
        )?)))
    }

    fn create(&self) -> io::Result<(String, File)> {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_millis();
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        for sequence in 0..1000 {
            let name = format!("take-{stamp}-{sequence:03}.wav");
            match self.0.open_with(&name, &options) {
                Ok(file) => return Ok((name, file.into_std())),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}

type Block<const N: usize> = [[i32; 2]; N];

#[derive(Debug, Default)]
struct Flags {
    stop: AtomicBool,
    submitting: AtomicBool,
    overflow: AtomicBool,
    ready: AtomicBool,
}

#[derive(Debug)]
struct Feed<const N: usize> {
    queue: Producer<Block<N>>,
    flags: Arc<Flags>,
}

/// Attach this endpoint to a graph master. Only the submission thread owns it.
#[derive(Debug)]
pub struct Tap<const N: usize> {
    pending: Consumer<Feed<N>>,
    active: Option<Feed<N>>,
}

impl<const N: usize> Tap<N> {
    /// Submit one accepted graph block. No file operations or waiting.
    pub fn submit(&mut self, samples: &Block<N>) {
        if let Ok(feed) = self.pending.pop() {
            self.active = Some(feed);
        }
        let Some(feed) = &mut self.active else { return };
        // The writer must either observe an in-flight push or know that
        // this producer has seen Stop. Never wait on the submission thread.
        feed.flags.submitting.store(true, Ordering::SeqCst);
        let stopped = feed.flags.stop.load(Ordering::SeqCst) || feed.queue.is_abandoned();
        if !stopped {
            if feed.queue.push(*samples).is_err() {
                feed.flags.overflow.store(true, Ordering::Release);
            } else {
                feed.flags.ready.store(true, Ordering::Release);
            }
        }
        feed.flags.submitting.store(false, Ordering::SeqCst);
        if stopped || feed.flags.overflow.load(Ordering::Acquire) {
            self.active = None;
        }
    }
}

/// Control side of a master tap. Start and finish on a non-audio worker.
#[derive(Debug)]
pub struct Recorder<const N: usize> {
    pending: Producer<Feed<N>>,
    previous: Weak<Flags>,
    directory: Recordings,
    rate: u32,
}

impl<const N: usize> Recorder<N> {
    /// Connect one tap to a recording directory at the master's sample rate in Hz.
    #[must_use]
    pub fn new(directory: Recordings, rate: u32) -> (Self, Tap<N>) {
        let (pending, receive) = RingBuffer::new(1);
        (
            Self {
                pending,
                directory,
                rate,
                previous: Weak::new(),
            },
            Tap {
                pending: receive,
                active: None,
            },
        )
    }

    /// Arm a fresh take. The caller owns its lifetime through the returned guard.
    /// # Errors
    /// Reports invalid format, unavailable tap, file or thread creation errors.
    pub fn start(&mut self) -> io::Result<Take> {
        if self
            .previous
            .upgrade()
            .is_some_and(|f| !f.stop.load(Ordering::Acquire))
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if self.pending.is_full() || self.pending.is_abandoned() {
            return Err(io::Error::other("recording tap unavailable"));
        }
        let header = header_bytes(self.rate, 0)?;
        let (name, mut file) = self.directory.create()?;
        file.write_all(&header)?;
        let rate = self.rate;
        let flags = Arc::new(Flags::default());
        let state = flags.clone();
        // A new queue for every take keeps a late submission from leaking
        // into the next file. 512 x 128 frames cover 1.49 s at 44.1 kHz.
        let (queue, mut blocks) = RingBuffer::new(512);
        let worker = thread::Builder::new()
            .name("wavegraph-wav".into())
            .spawn(move || {
                let mut output = BufWriter::with_capacity(65536, file);
                let mut bytes = 0_u32;
                let mut pcm = [[0_u8; 6]; N];
                let result = drain(&mut blocks, &state, &mut pcm, &mut output, &mut bytes);
                output.rewind()?;
                output.write_all(&header_bytes(rate, bytes)?)?;
                output.flush()?;
                output.get_ref().sync_data()?;
                result
            })?;
        self.previous = Arc::downgrade(&flags);
        self.pending
            .push(Feed {
                queue,
                flags: flags.clone(),
            })
            .map_err(|_| io::Error::other("recording tap busy"))?;
        Ok(Take {
            name,
            flags,
            worker: Some(worker),
        })
    }
}

/// An in-progress recording. Dropping the guard also drains and joins the writer.
#[derive(Debug)]
pub struct Take {
    name: String,
    flags: Arc<Flags>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl Take {
    /// Generated basename, relative to the recording directory.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Has the source submitted at least one block?
    #[must_use]
    pub fn ready(&self) -> bool {
        self.flags.ready.load(Ordering::Acquire)
    }
    /// Has the writer terminated early?
    #[must_use]
    pub fn ended(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
    /// Stop accepting audio and finalize the file.
    /// # Errors
    /// Reports dropouts, storage errors, an empty capture, or a failed writer.
    pub fn finish(mut self) -> io::Result<String> {
        self.join()?;
        Ok(core::mem::take(&mut self.name))
    }

    fn join(&mut self) -> io::Result<()> {
        self.flags.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.worker.take() {
            handle
                .join()
                .map_err(|_| io::Error::other("WAV writer panicked"))??;
        }
        Ok(())
    }
}

impl Drop for Take {
    fn drop(&mut self) {
        let _ = self.join();
    }
}

fn drain<const N: usize>(
    blocks: &mut Consumer<Block<N>>,
    state: &Flags,
    pcm: &mut [[u8; 6]; N],
    out: &mut impl Write,
    bytes: &mut u32,
) -> io::Result<()> {
    let size = u32::try_from(pcm.as_flattened().len()).map_err(io::Error::other)?;
    loop {
        let stopping =
            state.stop.load(Ordering::SeqCst) && !state.submitting.load(Ordering::SeqCst);
        while let Ok(block) = blocks.pop() {
            // Two signed 24-bit samples per frame. Clamp the Q23 mix's
            // headroom before discarding the sign-extension byte.
            for (frame, pair) in pcm.iter_mut().zip(block) {
                for (dest, value) in frame.as_chunks_mut::<3>().0.iter_mut().zip(pair) {
                    dest.copy_from_slice(&value.clamp(-8_388_608, 8_388_607).to_le_bytes()[..3]);
                }
            }
            let next = bytes
                .checked_add(size)
                .filter(|n| n.checked_add(36).is_some())
                .ok_or_else(|| io::Error::other("WAVE file reached the RIFF size limit"))?;
            out.write_all(pcm.as_flattened())?;
            *bytes = next;
        }
        if state.overflow.load(Ordering::Acquire) {
            return Err(io::Error::other("recording queue overflow"));
        }
        if stopping {
            if *bytes == 0 {
                return Err(io::Error::other("no audio captured"));
            }
            return Ok(());
        }
        if blocks.is_abandoned() && !state.stop.load(Ordering::Acquire) {
            return Err(io::Error::other("audio source disconnected"));
        }
        thread::sleep(Duration::from_millis(2));
    }
}

// RIFF WAVE PCM (Microsoft/IBM, Multimedia Programming Interface and
// Data Specifications 1.0, "Waveform Audio File Format"). The RIFF size
// excludes its 8-byte ID and length. The other 36 bytes precede the PCM.
fn header_bytes(rate: u32, bytes: u32) -> io::Result<[u8; 44]> {
    let byte_rate = rate
        .checked_mul(6)
        .filter(|v| *v > 0)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let riff = bytes.checked_add(36).ok_or(io::ErrorKind::InvalidInput)?;
    let mut h = *b"RIFF....WAVEfmt \x10\0\0\0\x01\0\x02\0........\x06\0\x18\0data....";
    h[4..8].copy_from_slice(&riff.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    h[40..44].copy_from_slice(&bytes.to_le_bytes());
    Ok(h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn exclusive_takes_finalize_clipped_signed_stereo_without_reusing_frames() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let (mut recorder, mut tap) = Recorder::<2>::new(Recordings::open(temp.path())?, 44_100);
        let first = recorder.start()?;
        tap.submit(&[[i32::MIN, i32::MAX], [-1, 1]]);
        assert!(first.ready());
        assert_eq!(
            recorder.start().expect_err("second take").kind(),
            io::ErrorKind::WouldBlock
        );
        let name = first.finish()?;
        let second = recorder.start()?;
        tap.submit(&[[0; 2]; 2]);
        let next = second.finish()?;
        assert_ne!(name, next);
        let file = fs::read(temp.path().join(name))?;
        assert_eq!(&file[..8], b"RIFF\x30\0\0\0");
        assert_eq!(&file[24..28], &44_100_u32.to_le_bytes());
        assert_eq!(&file[32..44], b"\x06\0\x18\0data\x0c\0\0\0");
        assert_eq!(
            &file[44..],
            &[0, 0, 128, 255, 255, 127, 255, 255, 255, 1, 0, 0]
        );
        assert_eq!(&fs::read(temp.path().join(next))?[44..], &[0; 12]);
        Ok(())
    }

    #[test]
    fn disconnected_source_and_empty_take_are_errors() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let (mut recorder, mut tap) = Recorder::<1>::new(Recordings::open(temp.path())?, 44_100);
        let empty = recorder.start()?;
        assert!(empty.finish().is_err());
        tap.submit(&[[0; 2]]);
        let take = recorder.start()?;
        tap.submit(&[[1; 2]]);
        drop(tap);
        for _ in 0..1000 {
            if take.ended() {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        assert!(take.finish().is_err());
        Ok(())
    }

    #[cfg(all(feature = "midi", feature = "wav", unix))]
    #[test]
    fn export_roles_stay_bound_to_the_original_directories() -> io::Result<()> {
        use crate::Exports;
        let temp = tempfile::tempdir()?;
        let songs = temp.path().join("songs");
        let rec = temp.path().join("rec");
        let moved = temp.path().join("moved");
        fs::create_dir(&songs)?;
        fs::create_dir(&rec)?;
        fs::write(songs.join("line.MID"), b"original")?;
        fs::write(songs.join("ignored.txt"), b"no")?;
        std::os::unix::fs::symlink(songs.join("line.MID"), songs.join("link.mid"))?;
        let roots = Exports::open(Some(&songs), Some(&songs), Some(&rec))?;
        assert!(
            Exports::open(Some(&songs), None, None)?
                .recordings()
                .is_none()
        );
        fs::rename(&rec, &moved)?;
        fs::create_dir(&rec)?;
        let (mut recorder, mut tap) =
            Recorder::<128>::new(roots.recordings().ok_or(io::ErrorKind::NotFound)?, 44_100);
        let take = recorder.start()?;
        tap.submit(&[[42; 2]; 128]);
        let file = take.finish()?;
        assert!(moved.join(&file).is_file());
        assert!(!rec.join(&file).exists());
        fs::copy(moved.join(&file), songs.join("music.wav"))?;
        let catalog = roots.scan(None)?;
        assert_eq!(catalog.entries().len(), 3);
        assert_eq!(catalog.section(0), "");
        assert_eq!(catalog.section(1), "midi/");
        assert_eq!(catalog.section(2), "recorded/");
        assert_eq!(catalog.entries()[1].track().title, "line");
        assert_ne!(roots.scan(None)?.generation(), catalog.generation());
        fs::rename(songs.join("line.MID"), songs.join("renamed.mid"))?;
        std::os::unix::fs::symlink("renamed.mid", songs.join("line.MID"))?;
        assert!(catalog.entries()[1].source().open().is_err());
        assert_eq!(fs::read(songs.join("renamed.mid"))?, b"original");
        Ok(())
    }
}
