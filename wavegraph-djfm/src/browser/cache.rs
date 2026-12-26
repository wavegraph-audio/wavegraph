//! Advisory BPM and key estimates for the current USB mount. The browser
//! never opens a song to draw a row. Forget the entire list on remount.

const COUNT: usize = 16;

#[derive(Clone, Copy)]
struct Hint {
    id: u32,
    bytes: u32,
    bpm: u32,
    key: &'static str,
}

pub(super) struct Cache {
    latest: [Hint; COUNT],
}

// FNV-1a over the full FAT path. Fold ASCII case to match the same
// recording in Files and in a catalog. Hash the directory and basename
// separately so a lookup needs no path buffer. A collision can display
// stale hints. No audio cursor or cue is ever retrieved by fingerprint.
fn extend(hash: u32, bytes: &[u8]) -> u32 {
    bytes.iter().fold(hash, |h, &b| {
        (h ^ u32::from(b.to_ascii_lowercase())).wrapping_mul(16_777_619)
    })
}

impl Cache {
    pub(super) const fn new() -> Self {
        Self {
            latest: [Hint {
                id: 0,
                bytes: 0,
                bpm: 0,
                key: "",
            }; COUNT],
        }
    }

    pub(super) fn id(path: &str) -> u32 {
        let seed = 2_166_136_261;
        let path = path.trim_start_matches('/');
        if path.is_empty() {
            seed
        } else {
            extend(extend(seed, b"/"), path.as_bytes())
        }
    }

    pub(super) fn row_id(dir: &str, file: &str) -> u32 {
        extend(extend(Self::id(dir), b"/"), file.as_bytes())
    }

    pub(super) fn lookup(&self, id: u32, size: Option<u64>) -> (u32, &'static str) {
        self.latest
            .iter()
            .find(|row| id != 0 && row.id == id && size.is_none_or(|s| s == u64::from(row.bytes)))
            .map_or((0, ""), |row| (row.bpm, row.key))
    }

    #[cfg(any(target_os = "none", test))]
    pub(super) fn remember(&mut self, id: u32, size: u64, bpm: u32, key: &'static str) {
        let Ok(bytes) = u32::try_from(size) else {
            return;
        };
        if id == 0 || bytes == 0 {
            return;
        }
        // A brief load may produce only one answer. Preserve the other
        // field from the last listen when the FAT size still agrees.
        let old = self.lookup(id, Some(size));
        let bpm = if bpm == 0 { old.0 } else { bpm };
        let key = if key.is_empty() { old.1 } else { key };
        if old != (bpm, key) {
            let n = self
                .latest
                .iter()
                .position(|r| r.id == id)
                .unwrap_or(COUNT - 1);
            self.latest[..=n].rotate_right(1);
            self.latest[0] = Hint {
                id,
                bytes,
                bpm,
                key,
            };
        }
    }
}
