//! A read-only snapshot of the audio files in an explicitly chosen directory.
use crate::{Library, Storage, Track, TrackMetadata, TrackSource, supports_path};
use alloc::sync::Arc;
use cap_std::{ambient_authority, fs::Dir};
use core::{convert::Infallible, hash::BuildHasher as _, num::NonZeroU64};
use std::collections::hash_map::RandomState;
use std::{
    io,
    path::{Path, PathBuf},
};

/// One indexed track. Its source retains the directory handle for future opens.
#[derive(Clone, Debug)]
pub struct LibraryEntry {
    metadata: Arc<TrackMetadata>,
    #[cfg(feature = "onelibrary-db")]
    catalog_musical: Option<crate::MusicalMetadata>,
    pub(crate) root: Arc<Dir>,
    #[cfg(feature = "rbox")]
    pub(crate) analysis: Option<crate::analysis_files::AnalysisFiles>,
    #[cfg(feature = "rbox")]
    pub(crate) vendor_analysis: Option<PathBuf>,
}

impl LibraryEntry {
    /// Normalized title, artist, album and library-relative filename.
    #[must_use]
    pub fn track(&self) -> &Track {
        &self.metadata.track
    }

    /// Metadata captured at enumeration, with artwork deferred until requested.
    #[must_use]
    pub fn metadata(&self) -> &TrackMetadata {
        &self.metadata
    }

    /// Resolve the source BPM and key for a browser row. Call on the scanning
    /// worker since missing fields may be supplied by a native sidecar.
    #[cfg(feature = "rbox")]
    #[must_use]
    pub fn musical_metadata(&self) -> crate::MusicalMetadata {
        let mut music = self.metadata.musical;
        if let Some(files) = self.analysis_files() {
            music.bpm_tenths = files.bpm_tenths().or(music.bpm_tenths);
            if (music.bpm_tenths.is_none() || music.key.is_none())
                && let Some(cached) = files.cached_metadata()
            {
                music = music.or(cached);
            }
        }
        music
    }

    /// Select this recording for decoding on a worker.
    #[must_use]
    pub fn source(&self) -> TrackSource {
        let source = TrackSource::scoped(self.root.clone(), self.track().path.clone());
        #[cfg(feature = "onelibrary-db")]
        if let Some(musical) = self.catalog_musical {
            return TrackSource {
                tags: Some((self.metadata.clone(), musical)),
                ..source
            };
        }
        source
    }

    /// Analysis storage attached when the application enabled it on this mount.
    #[cfg(feature = "rbox")]
    #[must_use]
    pub fn analysis_files(&self) -> Option<&crate::analysis_files::AnalysisFiles> {
        self.analysis.as_ref()
    }
}

/// Playable tracks in artist, title and filename order. Indices stay fixed for this snapshot.
#[derive(Debug, Default)]
pub struct DirectoryStorage {
    entries: Vec<LibraryEntry>,
    #[cfg(all(feature = "midi", feature = "record"))]
    sections: Option<(usize, usize)>,
    #[cfg(feature = "onelibrary-db")]
    catalog: Option<crate::onelibrary::OneLibrary>,
    notice: Option<String>,
}

/// Host-opened roots. The audio and MIDI directories are read-only.
/// Only the separate recording handle can create a new file.
#[cfg(all(feature = "midi", feature = "record"))]
#[derive(Debug, Default)]
pub struct Exports {
    audio: Option<Dir>,
    midi: Option<Arc<Dir>>,
    recordings: Option<crate::record::Recordings>,
}

#[cfg(all(feature = "midi", feature = "record"))]
impl Exports {
    /// Open the chosen directories once. Passing the same directory for
    /// audio and MIDI exports both sets of formats.
    /// # Errors
    /// Reports errors opening any requested root.
    pub fn open(
        audio: Option<&Path>,
        midi: Option<&Path>,
        recorded: Option<&Path>,
    ) -> io::Result<Self> {
        let dir = |path: &Path| Dir::open_ambient_dir(path, ambient_authority());
        Ok(Self {
            audio: audio.map(dir).transpose()?,
            midi: midi.map(dir).transpose()?.map(Arc::new),
            recordings: recorded.map(crate::record::Recordings::open).transpose()?,
        })
    }

    /// The optional create-only recording destination.
    #[must_use]
    pub fn recordings(&self) -> Option<crate::record::Recordings> {
        self.recordings.clone()
    }

    /// Re-enumerate through the same handles, assigning a new generation.
    /// A OneLibrary database only controls membership in the audio collection.
    /// # Errors
    /// Reports root enumeration errors.
    pub fn scan(&self, key: Option<&str>) -> io::Result<SongLibrary> {
        #[cfg(not(feature = "onelibrary-db"))]
        let _ = key;
        let mut library = match &self.audio {
            Some(root) => {
                #[cfg(feature = "onelibrary-db")]
                {
                    SongLibrary::from_dir_with_key(root.try_clone()?, key)?
                }
                #[cfg(not(feature = "onelibrary-db"))]
                {
                    SongLibrary::from_dir(root.try_clone()?)?
                }
            }
            None => SongLibrary::default(),
        };
        let entries = &mut library.storage.entries;
        let midi = entries.len();
        if let Some(root) = &self.midi {
            let tracks =
                SongLibrary::scan_files(root, crate::midi::supports_path, |root, path| {
                    let title = path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let track = Track {
                        path,
                        title,
                        artist: String::new(),
                        album: String::new(),
                    };
                    Ok(SongLibrary::row(
                        root,
                        TrackMetadata::new(track, true, None),
                    ))
                })?;
            entries.extend(tracks.storage.entries);
        }
        let recorded = entries.len();
        if let Some(folder) = &self.recordings {
            let tracks = SongLibrary::scan_files(
                &folder.0,
                |path| {
                    path.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
                        && supports_path(path)
                },
                SongLibrary::index,
            )?;
            entries.extend(tracks.storage.entries);
        }
        library.storage.sections = Some((midi, recorded));
        Ok(library)
    }
}

#[cfg(all(feature = "midi", feature = "record"))]
impl SongLibrary {
    /// Display-only section for an exported row. Never used to resolve a filename.
    #[must_use]
    pub fn section(&self, index: u32) -> &'static str {
        let Some((midi, recorded)) = self.storage.sections else {
            return "";
        };
        let i = index as usize;
        if i >= recorded {
            "recorded/"
        } else if i >= midi {
            "midi/"
        } else {
            ""
        }
    }
}

/// A desktop song library rooted in an open directory.
pub type SongLibrary = Library<DirectoryStorage>;

impl Storage for DirectoryStorage {
    type Entry<'a> = &'a LibraryEntry;
    type Metadata<'a> = &'a TrackMetadata;
    type Source = TrackSource;
    type Error = Infallible;
    fn entry(&self, index: u32) -> Result<Option<Self::Entry<'_>>, Self::Error> {
        Ok(usize::try_from(index)
            .ok()
            .and_then(|i| self.entries.get(i)))
    }
    fn metadata(&self, index: u32) -> Result<Option<&TrackMetadata>, Self::Error> {
        Ok(self.entry(index)?.map(LibraryEntry::metadata))
    }
    fn source(&self, index: u32) -> Result<Option<TrackSource>, Self::Error> {
        Ok(self.entry(index)?.map(LibraryEntry::source))
    }
}

impl Default for SongLibrary {
    fn default() -> Self {
        Self::from_entries(Vec::new())
    }
}

#[cfg(feature = "rbox")]
impl crate::AnalysisStorage for DirectoryStorage {
    type Analysis<'a> = &'a crate::analysis_files::AnalysisFiles;
    fn analysis(&self, index: u32) -> Result<Option<Self::Analysis<'_>>, Self::Error> {
        Ok(self.entry(index)?.and_then(LibraryEntry::analysis_files))
    }
}

impl SongLibrary {
    /// Attach native sidecars and discover per-recording rekordbox analysis on this mount.
    #[cfg(feature = "rbox")]
    #[must_use]
    pub fn with_analysis_files(mut self) -> Self {
        crate::analysis_files::associate(&mut self.storage.entries);
        self
    }
    fn from_entries(mut entries: Vec<LibraryEntry>) -> Self {
        fn key(entry: &LibraryEntry) -> (&str, &str, &Path) {
            let t = entry.track();
            (&t.artist, &t.title, &t.path)
        }
        entries.sort_by(|a, b| key(a).cmp(&key(b)));
        Self::mount(
            DirectoryStorage {
                entries,
                ..Default::default()
            },
            NonZeroU64::new(RandomState::new().hash_one(())).unwrap_or(NonZeroU64::MIN),
        )
    }
    /// Original catalog, including ordered playlists, when this snapshot came from OneLibrary.
    #[cfg(feature = "onelibrary-db")]
    #[must_use]
    pub fn onelibrary(&self) -> Option<&crate::onelibrary::OneLibrary> {
        self.storage.catalog.as_ref()
    }

    /// Reason a present device catalog could not be used and directory browsing was selected.
    #[must_use]
    pub fn notice(&self) -> Option<&str> {
        self.storage.notice.as_deref()
    }

    /// Mount an exported volume using a passphrase supplied by the host application.
    /// A readable OneLibrary defines membership. A missing or unreadable database permits
    /// ordinary folder browsing. An unreadable database is reported by [`Self::notice`].
    /// # Errors
    /// Reports errors enumerating the chosen root.
    #[cfg(feature = "onelibrary-db")]
    pub fn from_dir_with_key(dir: Dir, passphrase: Option<&str>) -> io::Result<Self> {
        let root = Arc::new(dir);
        let notice = match crate::onelibrary::read_export(&root, passphrase) {
            Ok(Some(catalog)) => {
                let mut entries = Vec::new();
                for row in catalog.tracks() {
                    let path = PathBuf::from(&row.path);
                    if !supports_path(&path) {
                        continue;
                    }
                    let Ok(mut entry) = Self::index(&root, path) else {
                        continue;
                    };
                    let musical = row.musical_metadata();
                    entry.catalog_musical = Some(musical);
                    let tags = Arc::make_mut(&mut entry.metadata);
                    tags.musical = musical.or(tags.musical);
                    if !row.title.trim().is_empty() {
                        tags.track.title.clone_from(&row.title);
                        tags.title_from_filename = false;
                    }
                    if !row.artist.is_empty() {
                        tags.track.artist.clone_from(&row.artist);
                    }
                    if !row.album.is_empty() {
                        tags.track.album.clone_from(&row.album);
                    }
                    #[cfg(feature = "rbox")]
                    {
                        entry.vendor_analysis = row.analysis_path.as_deref().map(PathBuf::from);
                    }
                    entries.push(entry);
                }
                let mut library = Self::from_entries(entries);
                library.storage.catalog = Some(catalog);
                return Ok(library);
            }
            Ok(None) => None,
            Err(e) => Some(format!("OneLibrary unavailable ({e})")),
        };
        let mut library = Self::scan_directory(&root)?;
        library.storage.notice = notice;
        Ok(library)
    }
    /// Open a directory explicitly chosen by the application and index its playable files.
    ///
    /// # Errors
    /// Returns an error if the root cannot be opened or enumerated.
    pub fn open(directory: &Path) -> io::Result<Self> {
        Self::from_dir(Dir::open_ambient_dir(directory, ambient_authority())?)
    }

    /// Open a directory explicitly selected by a host with a device-database passphrase.
    /// # Errors
    /// Reports errors opening or enumerating the exported root.
    #[cfg(feature = "onelibrary-db")]
    pub fn open_with_key(directory: &Path, key: Option<&str>) -> io::Result<Self> {
        Self::from_dir_with_key(Dir::open_ambient_dir(directory, ambient_authority())?, key)
    }

    /// Index an already-open directory without acquiring further ambient authority.
    /// Unreadable, unsupported and symlink entries are skipped.
    ///
    /// # Errors
    /// Returns an error if the root cannot be enumerated.
    pub fn from_dir(dir: Dir) -> io::Result<Self> {
        #[cfg(feature = "onelibrary-db")]
        {
            Self::from_dir_with_key(dir, None)
        }
        #[cfg(not(feature = "onelibrary-db"))]
        {
            Self::scan_directory(&Arc::new(dir))
        }
    }

    fn scan_directory(root: &Arc<Dir>) -> io::Result<Self> {
        Self::scan_files(root, supports_path, Self::index)
    }

    fn scan_files(
        root: &Arc<Dir>,
        accepts: impl Fn(&Path) -> bool,
        index: impl Fn(&Arc<Dir>, PathBuf) -> io::Result<LibraryEntry>,
    ) -> io::Result<Self> {
        let mut pending = vec![PathBuf::new()];
        let mut entries = Vec::new();
        while let Some(parent) = pending.pop() {
            let children = match crate::source::in_directory(root, &parent, Dir::entries) {
                Ok(entries) => entries,
                Err(error) if parent.as_os_str().is_empty() => return Err(error),
                Err(_) => continue,
            };
            for child in children.flatten() {
                let Ok(kind) = child.file_type() else {
                    continue;
                };
                let name = parent.join(child.file_name());
                if kind.is_dir() {
                    pending.push(name);
                } else if kind.is_file()
                    && accepts(&name)
                    && let Ok(entry) = index(root, name)
                {
                    entries.push(entry);
                }
            }
        }
        Ok(Self::from_entries(entries))
    }

    /// Open a file-picker selection or export root with an optional SQLCipher passphrase.
    /// # Errors
    /// Reports errors opening the selection.
    #[cfg(feature = "onelibrary-db")]
    pub fn from_selection_with_key(path: &Path, passphrase: Option<&str>) -> io::Result<Self> {
        if path.is_dir() {
            Self::from_dir_with_key(
                Dir::open_ambient_dir(path, ambient_authority())?,
                passphrase,
            )
        } else {
            Self::from_selection(path)
        }
    }

    /// Index a directory or one explicitly selected file, as in a desktop file picker.
    ///
    /// # Errors
    /// Reports errors opening the selection or indexing a single file.
    pub fn from_selection(path: &Path) -> io::Result<Self> {
        if path.is_dir() {
            return Self::open(path);
        }
        let name = path
            .file_name()
            .filter(|_| supports_path(path))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected a supported audio file or directory",
                )
            })?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let root = Arc::new(Dir::open_ambient_dir(parent, ambient_authority())?);
        Ok(Self::from_entries(vec![Self::index(&root, name.into())?]))
    }

    fn index(root: &Arc<Dir>, name: PathBuf) -> io::Result<LibraryEntry> {
        let source = TrackSource::scoped(root.clone(), name);
        Ok(Self::row(root, source.read_metadata(false)?))
    }

    fn row(root: &Arc<Dir>, metadata: TrackMetadata) -> LibraryEntry {
        LibraryEntry {
            metadata: Arc::new(metadata),
            #[cfg(feature = "onelibrary-db")]
            catalog_musical: None,
            root: root.clone(),
            #[cfg(feature = "rbox")]
            analysis: None,
            #[cfg(feature = "rbox")]
            vendor_analysis: None,
        }
    }

    /// Snapshot entries, with library-relative names and normalized display tags.
    #[must_use]
    pub fn entries(&self) -> &[LibraryEntry] {
        &self.storage.entries
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "mp3")]
    use std::fs;

    #[cfg(all(unix, feature = "wav"))]
    #[test]
    fn selections_follow_the_open_root_and_refuse_redirected_files() -> io::Result<()> {
        use std::{fs, os::unix::fs::symlink};
        let tmp = std::env::temp_dir().join(format!("wg-library-root-{}", std::process::id()));
        fs::create_dir(&tmp)?;
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(tmp.clone());
        let root = tmp.join("music");
        let outside = tmp.join("outside");
        fs::create_dir_all(root.join("set"))?;
        fs::create_dir(&outside)?;
        let wav = include_bytes!("../tests/fixtures/tone.wav");
        fs::write(root.join("set/tone.wav"), wav)?;
        fs::write(outside.join("tone.wav"), wav)?;
        symlink(&outside, root.join("linked-folder"))?;
        symlink(outside.join("tone.wav"), root.join("linked-file.wav"))?;
        let lib = SongLibrary::open(&root)?;
        let [entry] = lib.entries() else {
            return Err(io::Error::other("expected one regular audio file"));
        };
        assert_eq!(entry.track().path, Path::new("set/tone.wav"));
        let source = entry.source();
        let moved = tmp.join("moved");
        fs::rename(root, &moved)?;
        assert!(source.read_metadata(false).is_ok());
        fs::rename(moved.join("set"), moved.join("saved"))?;
        symlink(&outside, moved.join("set"))?;
        assert!(source.read_metadata(false).is_err());
        fs::remove_file(moved.join("set"))?;
        fs::rename(moved.join("saved"), moved.join("set"))?;
        fs::remove_file(moved.join("set/tone.wav"))?;
        fs::write(moved.join("other.wav"), wav)?;
        symlink("../other.wav", moved.join("set/tone.wav"))?;
        assert!(source.read_metadata(false).is_err());
        fs::remove_file(moved.join("set/tone.wav"))?;
        symlink(outside.join("tone.wav"), moved.join("set/tone.wav"))?;
        assert!(source.read_metadata(true).is_err());
        Ok(())
    }

    #[test]
    #[cfg(feature = "mp3")]
    fn modern_title_and_legacy_artist_and_album_survive_a_folder_scan() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("wavegraph-dj-tags-{}", std::process::id()));
        let subdir = dir.join("set");
        fs::create_dir(&dir)?;
        fs::create_dir(&subdir)?;
        let tagged = subdir.join("record.MP3");
        let mut bytes = b"ID3\x03\0\0\0\0\0\x2eTIT2\0\0\0\x06\0\0\0Fresh\
            TBPM\0\0\0\x07\0\0\x00127.95TKEY\0\0\0\x03\0\0\0Am"
            .to_vec();
        let mut legacy = [0; 128];
        legacy[..6].copy_from_slice(b"TAGOld");
        legacy[33..36].copy_from_slice(b"Ada");
        legacy[63..67].copy_from_slice(b"Live");
        let mut frame = [0; 417];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        let audio = frame.repeat(3);
        bytes.extend_from_slice(&audio);
        bytes.extend(legacy);
        fs::write(&tagged, bytes)?;
        fs::write(dir.join("untagged.mp3"), audio)?;
        fs::write(dir.join("broken.mp3"), b"unrecognized audio")?;
        fs::write(dir.join("ignore.txt"), [])?;
        let library = SongLibrary::open(&dir)?;
        let music = library.entries()[1].metadata().musical;
        assert_eq!(music.bpm_tenths.map(core::num::NonZeroU16::get), Some(1280));
        assert_eq!(music.key.map(crate::key::Key::camelot), Some("8A"));
        assert_eq!(
            TrackSource::local(tagged).read_metadata(true)?.musical,
            music
        );
        let tracks: Vec<_> = library.entries().iter().map(LibraryEntry::track).collect();
        fs::remove_dir_all(dir)?;
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].title, "untagged");
        assert_eq!(
            (&*tracks[1].title, &*tracks[1].artist, &*tracks[1].album),
            ("Fresh", "Ada", "Live")
        );
        Ok(())
    }

    #[test]
    fn mixed_library_scans_only_playable_tracks() -> io::Result<()> {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let library = SongLibrary::open(&directory)?;
        // Both MPEG-4 files have the same extension. Check the result against
        // the enabled codec for each, even in an AAC-only or ALAC-only build.
        for (file, codec_extension) in [
            ("tone.mp3", "mp3"),
            ("tone.wav", "wav"),
            ("tone.aiff", "aiff"),
            ("tone.ogg", "ogg"),
            ("tone.flac", "flac"),
            ("aac.m4a", "aac"),
            ("lossless.m4a", "alac"),
            ("raw.aac", "aac"),
        ] {
            let path = directory.join(file);
            let enabled = supports_path(&path.with_extension(codec_extension));
            assert_eq!(
                library
                    .entries()
                    .iter()
                    .any(|entry| entry.track().path == Path::new(file)),
                enabled,
                "{file}"
            );
        }
        Ok(())
    }
}
