//! Stream the compact v1 JSON emitted by wavegraph-media's
//! `OneLibrary::to_snapshot`. Only the flat recording array is needed.
//! The USB task owns one 4 KiB scratch page shared by every saved cursor.
//! The database, playlist array, and strings never need a heap.

use super::{catalog::Track, label};
use fm1_fat32::{BLOCK_SIZE, BlockDevice, Error, File, Volume};

const PREFIX: &[u8] = br#"{"version":1,"tracks":["#;

#[derive(Clone, Copy, Debug)]
pub(super) struct Cursor {
    sector: File,
    skip: usize,
    first: bool,
    done: bool,
}

pub(super) async fn open<D: BlockDevice>(
    volume: &mut Volume<D>,
    mut file: File,
    buf: &mut [u8; 4096],
) -> Result<Option<Cursor>, Error<D::Error>> {
    // Match the exporter's 64 MiB limit. The exact prefix also distinguishes
    // a snapshot from an unrelated tracks.json on the same volume.
    if file.size() > 64 * 1024 * 1024
        || volume
            .read_file(&mut file, &mut buf[..PREFIX.len()])
            .await?
            != PREFIX.len()
        || &buf[..PREFIX.len()] != PREFIX
    {
        return Ok(None);
    }
    Ok(Some(Cursor {
        sector: file,
        skip: 0,
        first: true,
        done: false,
    }))
}

impl Cursor {
    // The last sector of one row usually contains the start of the next.
    // Save its file cursor and byte offset. Re-reading this sector normally
    // hits the FAT cache, and restoring a bookmark requires no cluster walk.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "All offsets lie in a single 4 KiB buffer."
    )]
    pub(super) async fn next<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        buf: &mut [u8; 4096],
    ) -> Result<Option<Track>, Error<D::Error>> {
        if self.done {
            return Ok(None);
        }
        let mut file = self.sector;
        let mut start = self.skip;
        let mut used = 0;
        let mut quoted = false;
        let mut escape = false;
        let mut leading = true;
        while used < buf.len() {
            let before = file;
            let room = BLOCK_SIZE
                - (usize::try_from(file.position()).map_err(|_| Error::InvalidName)? % BLOCK_SIZE);
            let stop = buf.len().min(used + room);
            let n = volume.read_file(&mut file, &mut buf[used..stop]).await?;
            if n == 0 {
                return Err(Error::InvalidName);
            }
            // Stop on the first unquoted closing brace. Punctuation in
            // escaped titles and nested-looking strings is just text.
            for i in used.max(start)..used + n {
                let byte = buf[i];
                if leading {
                    leading = false;
                    if byte == b']' {
                        self.done = true;
                        return Ok(None);
                    }
                    if !self.first {
                        if byte != b',' {
                            return Err(Error::InvalidName);
                        }
                        start += 1;
                        continue;
                    }
                }
                match byte {
                    _ if escape => escape = false,
                    b'\\' if quoted => escape = true,
                    b'"' => quoted = !quoted,
                    b'}' if !quoted => {
                        let row = parse(&mut buf[start..=i]).ok_or(Error::InvalidName)?;
                        self.first = false;
                        if i + 1 == used + n {
                            self.sector = file;
                            self.skip = 0;
                        } else {
                            self.sector = before;
                            self.skip = i + 1 - used;
                        }
                        return Ok(Some(row));
                    }
                    _ => {}
                }
            }
            used += n;
        }
        Err(Error::InvalidName)
    }
}

/// Decode a JSON string in place. A Unicode escape occupies six source
/// bytes and needs at most three UTF-8 bytes for a single scalar. The
/// exporter writes supplementary characters directly in UTF-8.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Decoding cannot grow the input slice."
)]
fn string<'a>(input: &mut &'a mut [u8]) -> Option<&'a str> {
    let [b'"', bytes @ ..] = core::mem::take(input) else {
        return None;
    };
    let (mut read, mut written) = (0, 0);
    loop {
        let mut byte = *bytes.get(read)?;
        read += 1;
        match byte {
            b'"' => {
                let (value, rest) = bytes.split_at_mut(read);
                *input = rest;
                return core::str::from_utf8(&value[..written]).ok();
            }
            0..=31 => return None,
            b'\\' => {
                let code = *bytes.get(read)?;
                read += 1;
                byte = match code {
                    b'"' | b'/' | b'\\' => code,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'f' => 12,
                    b'b' => 8,
                    b'u' => {
                        let digits = core::str::from_utf8(bytes.get(read..read + 4)?).ok()?;
                        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                            return None;
                        }
                        let ch = char::from_u32(u32::from_str_radix(digits, 16).ok()?)?;
                        read += 4;
                        written += ch.encode_utf8(&mut bytes[written..read]).len();
                        continue;
                    }
                    _ => return None,
                };
            }
            _ => {}
        }
        bytes[written] = byte;
        written += 1;
    }
}

/// Keep the recording and optional analysis paths. Leave album and
/// other unneeded fields in the scratch buffer.
fn parse(bytes: &mut [u8]) -> Option<Track> {
    let [b'{', mut_body @ .., b'}'] = bytes else {
        return None;
    };
    let mut body = mut_body;
    let mut analysis = None;
    let (mut path, mut title, mut artist, mut key, mut bpm) = (None, "", "", "", 0);
    loop {
        let name = string(&mut body)?;
        let [b':', rest @ ..] = body else { return None };
        body = rest;
        if body.first() == Some(&b'"') {
            let value = string(&mut body)?;
            match name {
                "path" if path.is_none() => path = Some(value),
                "path" | "bpm_centi" => return None,
                "analysis_path" => analysis = super::analysis::path(value),
                "title" => title = value,
                "artist" => artist = value,
                "key_name" => key = value,
                _ => {}
            }
        } else {
            let n = body.iter().position(|&b| b == b',').unwrap_or(body.len());
            let (token, rest) = body.split_at_mut(n);
            body = rest;
            if name == "path" || token.is_empty() {
                return None;
            }
            if token != b"null" {
                if !token.iter().all(u8::is_ascii_digit) {
                    return None;
                }
                if name == "bpm_centi" {
                    bpm = core::str::from_utf8(token).ok()?.parse().ok()?;
                }
            }
        }
        match body {
            [] => break,
            [b',', rest @ ..] => body = rest,
            _ => return None,
        }
    }
    let path = path?;
    if title.trim().is_empty() {
        let leaf = path.rsplit('/').next()?;
        title = leaf.rsplit_once('.').map_or(leaf, |(stem, _)| stem);
    }
    Some(Track {
        path: path.try_into().ok()?,
        analysis,
        title: super::catalog::title(title),
        artist: super::catalog::artist(artist),
        // Keep a Unicode flat or sharp intact for the shared key parser.
        key: key.trim().try_into().unwrap_or_else(|_| label(key)),
        bpm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

    async fn mount(data: &[u8]) -> (Volume<RamCard>, File) {
        let spec = FileSpec {
            short: "TRACKS  JSN",
            name: "tracks.json",
            long: true,
            data,
        };
        let mut volume = Volume::mount(RamCard::new(fat32_image(false, &[spec])))
            .await
            .expect("mount");
        let file = volume.open_file("tracks.json").await.expect("open");
        (volume, file)
    }

    #[test]
    fn escapes_multisector_titles_and_bookmarks() {
        embassy_futures::block_on(async {
            let data = concat!(
                r#"{"version":1,"tracks":[{"id":1,"path":"A/Été.mp3","title":"} \"acid\" \\ {","#,
                r#""artist":"A\u0026B","album":"PAD","bpm_centi":12925,"key_name":"Am","#,
                r#""analysis_path":"/PIONEER/USBANLZ/P01/ANLZ0000.DAT"},"#,
                r#"{"id":2,"path":"V/Mix.wav","title":"","artist":"","album":"","bpm_centi":null,"analysis_path":null}],"playlists":[]}"#,
            ).replace("PAD", &"x".repeat(1018));
            let (mut volume, file) = mount(data.as_bytes()).await;
            let mut buf = [0; 4096];
            let mut cursor = open(&mut volume, file, &mut buf)
                .await
                .expect("read")
                .expect("catalog");
            let a = cursor
                .next(&mut volume, &mut buf)
                .await
                .expect("first")
                .expect("track");
            assert_eq!(a.path.as_str(), "A/Été.mp3");
            assert_eq!(a.title.as_str(), r#"} "acid" \ {"#);
            assert_eq!(a.artist.as_str(), "A&B");
            assert_eq!(a.bpm, 12925);
            assert_eq!(
                a.analysis.as_deref(),
                Some("/PIONEER/USBANLZ/P01/ANLZ0000.DAT")
            );
            assert_eq!(a.key.as_str(), "Am");
            let saved = cursor;
            for _ in 0..2 {
                cursor = saved;
                buf.fill(0xa5);
                let b = cursor
                    .next(&mut volume, &mut buf)
                    .await
                    .expect("second")
                    .expect("track");
                assert_eq!(b.title.as_str(), "Mix");
                assert_eq!(b.bpm, 0);
                assert!(
                    cursor
                        .next(&mut volume, &mut buf)
                        .await
                        .expect("end")
                        .is_none()
                );
            }
        });
    }

    #[test]
    fn separators_on_either_side_of_a_sector_boundary() {
        embassy_futures::block_on(async {
            let header = r#"{"version":1,"tracks":[{"path":"A.mp3","album":""#;
            for end in 510_usize..=514 {
                let mut data = header.to_owned();
                data.push_str(&"x".repeat(end.saturating_sub(header.len()).saturating_sub(2)));
                data.push_str(r#""},{"path":"B.mp3"}],"playlists":[]}"#);
                let (mut volume, file) = mount(data.as_bytes()).await;
                let mut buf = [0; 4096];
                let mut cursor = open(&mut volume, file, &mut buf)
                    .await
                    .expect("read")
                    .expect("snapshot");
                for path in ["A.mp3", "B.mp3"] {
                    let track = cursor
                        .next(&mut volume, &mut buf)
                        .await
                        .expect("read")
                        .expect("row");
                    assert_eq!(track.path.as_str(), path);
                }
                assert!(
                    cursor
                        .next(&mut volume, &mut buf)
                        .await
                        .expect("end")
                        .is_none()
                );
            }
        });
    }

    #[test]
    fn empty_and_truncated_snapshots_are_distinct() {
        embassy_futures::block_on(async {
            let mut buf = [0; 4096];
            for (data, valid) in [
                (r#"{"version":1,"tracks":[],"playlists":[]}"#, true),
                (r#"{"version":1,"tracks":[{"path":"A.mp3""#, false),
            ] {
                let (mut volume, file) = mount(data.as_bytes()).await;
                let mut cursor = open(&mut volume, file, &mut buf)
                    .await
                    .expect("read")
                    .expect("snapshot");
                let result = cursor.next(&mut volume, &mut buf).await;
                if valid {
                    assert!(matches!(result, Ok(None)));
                } else {
                    assert!(matches!(result, Err(Error::InvalidName)));
                }
            }
        });
    }

    #[test]
    fn reject_ambiguous_or_damaged_rows() {
        for s in [
            r#"{"path":"A","path":"B"}"#,
            r#"{"path":"\uD800"}"#,
            r#"{"path":"A","bpm_centi":4294967296}"#,
            r#"{"path":"broken\}"#,
        ] {
            assert!(parse(&mut s.as_bytes().to_vec()).is_none());
        }
    }
}
