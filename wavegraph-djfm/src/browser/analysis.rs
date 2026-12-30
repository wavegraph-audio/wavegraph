//! Read hot cues, the PWAV overview, and one FAT cursor at the scrolling waveform.
//! Prefer PWV5 color detail and fall back to monochrome PWV3.
//! See the rekordbox ANLZ format notes linked from wavegraph_media::anlz.
use super::Visual;
use core::cell::Cell;
use fm1_fat32::{BlockDevice, Error, File, Volume};
use wavegraph_media::{ExportPath, anlz};
use wavegraph_rbox::cues::{HotCueList, HotCues, hot_cues};

pub(super) type Path = heapless::String<128>;

// During analysis the catalog's trial decoder is idle. Borrow its space
// for cue tags only. A full DAT or EXT can occupy several MiB.
pub(crate) type CueBytes = heapless::Vec<u8, 7168>;

/// The streaming reader lends the bytes after each 12-byte tag header.
/// Reassemble just the cue sections in a minimal PMAI container so rbox
/// owns record lengths, slot numbering, loop starts, and duplicate checks.
fn cue_chunk(
    bytes: &mut CueBytes,
    tag: [u8; 4],
    extra: u32,
    offset: u32,
    total: u32,
    data: &[u8],
) -> Option<()> {
    if offset == 0 {
        bytes.extend_from_slice(&tag).ok()?;
        bytes
            .extend_from_slice(&extra.checked_add(12)?.to_be_bytes())
            .ok()?;
        bytes
            .extend_from_slice(&total.checked_add(12)?.to_be_bytes())
            .ok()?;
    }
    bytes.extend_from_slice(data).ok()
}

/// The first slice of a waveform payload may start partway through a
/// sector. Keeping its starting cursor makes CUE independent of the
/// preceding tags and of the length of the FAT chain.
#[derive(Clone, Copy)]
pub(crate) struct Detail {
    pub anchor: File,
    pub skip: u16,
    /// Both formats have 150 columns per second.
    pub columns: u32,
    /// Two-byte PWV5 entries when set, one-byte PWV3 entries otherwise.
    pub rgb: bool,
}

impl Detail {
    /// The parser lends a subslice of the latest refill. Check its extent
    /// before using the relative address as a file offset.
    fn at((anchor, base): (File, usize), bytes: &[u8], columns: u32, rgb: bool) -> Option<Self> {
        let skip = bytes.as_ptr().addr().checked_sub(base)?;
        (skip.checked_add(bytes.len())? <= 512).then_some(Self {
            anchor,
            skip: u16::try_from(skip).ok()?,
            columns,
            rgb,
        })
    }
}

// Event::Other includes the tag-specific header. Its first two words
// can straddle a sector. Keep only those words until the first payload
// byte arrives, then let the parser validate the rest of the file.
enum ColorDetail {
    Absent,
    Header([u8; 8]),
    Found(Detail),
    Invalid,
}

impl ColorDetail {
    fn visit(&mut self, sector: (File, usize), extra: u32, offset: u32, total: u32, data: &[u8]) {
        // A second PWV5 tag makes the color timeline ambiguous. A valid
        // monochrome timeline in the same file is still usable.
        if offset == 0 {
            *self = if matches!(self, Self::Absent) && extra == 12 {
                Self::Header([0; 8])
            } else {
                Self::Invalid
            };
        }
        let Self::Header(fields) = self else { return };
        let start = usize::try_from(offset).expect("4 MiB file");
        if let Some(rest) = fields.get_mut(start..) {
            let n = rest.len().min(data.len());
            rest[..n].copy_from_slice(&data[..n]);
        }
        // A refill can end exactly at the header boundary. Associate the
        // cursor with the following sector in that case.
        let skip = 12_usize.saturating_sub(start);
        if data.len() <= skip {
            return;
        }
        let [a, b, c, d, e, f, g, h] = *fields;
        let width = u32::from_be_bytes([a, b, c, d]);
        let columns = u32::from_be_bytes([e, f, g, h]);
        *self = if width == 2 && columns.checked_mul(2) == Some(total.saturating_sub(12)) {
            Detail::at(sector, &data[skip..], columns, true).map_or(Self::Invalid, Self::Found)
        } else {
            Self::Invalid
        };
    }
}

/// Follow the same export directory and naming rules as
/// Recording::primary_analysis without allocating the full catalog.
pub(super) fn path(raw: &str) -> Option<Path> {
    let relative = ExportPath::parse(raw).ok()?.as_str();
    let name = relative
        .strip_prefix("PIONEER/USBANLZ/")?
        .rsplit('/')
        .next()?;
    let (stem, ext) = name.rsplit_once('.')?;
    if !ext.eq_ignore_ascii_case("dat")
        || stem.len() != 8
        || !stem.get(..4)?.eq_ignore_ascii_case("ANLZ")
        || !stem.get(4..)?.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let mut result = Path::new();
    result.push('/').ok()?;
    result.push_str(relative).ok()?;
    Some(result)
}

/// A broken or missing companion is optional. A failed block device
/// invalidates the mount, just as it does for directory reads.
async fn companion<D: BlockDevice>(
    volume: &mut Volume<D>,
    path: &str,
    recording: &str,
    visual: &mut Visual,
    mut tags: Option<&mut CueBytes>,
    service: &mut impl AsyncFnMut(&mut Volume<D>) -> Result<(), Error<D::Error>>,
) -> Result<(Option<Detail>, Option<HotCueList>), Error<D::Error>> {
    let mut file = match volume.open_file(path).await {
        Ok(file) if file.size() <= 4 * 1024 * 1024 => file,
        Err(Error::Device(error)) => return Err(Error::Device(error)),
        _ => return Ok((None, None)),
    };

    // Decode into scratch space first. An invalid tag late in the file
    // must not publish a partial trace or erase a good DAT overview.
    let mut overview = heapless::Vec::<u8, 400>::new();
    let mut detail: Option<Detail> = None;
    let mut color = ColorDetail::Absent;
    let mut contiguous = true;
    let sector = Cell::new((file, 0_usize));
    let mut tempo = 0;
    let mut fits = true;
    let mut expected = recording.trim_start_matches('/').encode_utf16();
    let mut first = true;
    let mut valid = true;
    if let Some(tags) = tags.as_deref_mut() {
        tags.clear();
        tags.extend_from_slice(b"PMAI\0\0\0\x0c\0\0\0\0")
            .expect("PMAI header");
    }
    let mut cues_fit = tags.is_some();
    let mut buffer = [0; 512];
    let result = anlz::read(
        &mut buffer,
        async |dst| {
            embassy_futures::yield_now().await;
            service(volume).await?;
            sector.set((file, dst.as_ptr().addr()));
            volume.read_file(&mut file, dst).await
        },
        |event| match event {
            // If PPTH is present, compare UTF-16 units as they arrive.
            // The root slash is optional. Zero terminates the exact path.
            anlz::Event::PathUnit(unit) => {
                if unit == 0 {
                    valid &= expected.next().is_none() && !first;
                    expected = recording.trim_start_matches('/').encode_utf16();
                    first = true;
                } else {
                    if !first || unit != u16::from(b'/') {
                        valid &= expected.next() == Some(unit);
                    }
                    first = false;
                }
            }
            anlz::Event::Preview(bytes) => fits &= overview.extend_from_slice(bytes).is_ok(),
            anlz::Event::Other {
                tag,
                header_extra,
                offset,
                total,
                data,
            } if &tag == b"PWV5" => color.visit(sector.get(), header_extra, offset, total, data),
            anlz::Event::Other {
                tag,
                header_extra,
                offset,
                total,
                data,
            } if cues_fit && matches!(&tag, b"PCOB" | b"PCO2") => {
                if let Some(tags) = tags.as_deref_mut() {
                    cues_fit = cue_chunk(tags, tag, header_extra, offset, total, data).is_some();
                }
            }
            anlz::Event::Detail(bytes) => {
                // Never concatenate disjoint PWV3 tags. The intervening
                // header bytes would masquerade as waveform data.
                let Some(part) = Detail::at(sector.get(), bytes, 0, false) else {
                    contiguous = false;
                    return;
                };
                let run = detail.get_or_insert(part);
                let offset = |cursor: File, n: u16| cursor.position().saturating_add(u64::from(n));
                contiguous &= offset(run.anchor, run.skip).saturating_add(u64::from(run.columns))
                    == offset(part.anchor, part.skip);
                run.columns = run
                    .columns
                    .saturating_add(u32::try_from(bytes.len()).expect("one sector"));
            }
            anlz::Event::Beat {
                tempo_centi_bpm, ..
            } if tempo == 0 => {
                tempo = u32::from(tempo_centi_bpm);
            }
            _ => {}
        },
    )
    .await;
    match result {
        Err(anlz::Error::Read(Error::Device(error))) => return Err(Error::Device(error)),
        Ok(()) if valid => {}
        _ => return Ok((None, None)),
    }
    if fits && !overview.is_empty() && visual.overview.is_empty() {
        visual.overview = overview;
    }
    if visual.bpm == 0 {
        visual.bpm = tempo;
    }
    // Publish only after all tags and the recording path passed validation.
    // A damaged or oversized cue list must not cost the deck its waveform.
    let cues = if let Some(tags) = tags
        && cues_fit
        && tags.len() > 12
    {
        let len = u32::try_from(tags.len()).expect("bounded cue buffer");
        tags[8..12].copy_from_slice(&len.to_be_bytes());
        hot_cues(tags).ok().flatten()
    } else {
        None
    };
    let detail = match color {
        ColorDetail::Found(rgb) => Some(rgb),
        _ if contiguous => detail,
        _ => None,
    };
    Ok((detail, cues))
}

pub(crate) async fn read<D: BlockDevice>(
    volume: &mut Volume<D>,
    mut path: Path,
    recording: &str,
    visual: &mut Visual,
    mut tags: Option<&mut CueBytes>,
    service: &mut impl AsyncFnMut(&mut Volume<D>) -> Result<(), Error<D::Error>>,
) -> Result<(Option<Detail>, Option<HotCues>), Error<D::Error>> {
    let (detail, basic) = companion(
        volume,
        &path,
        recording,
        visual,
        tags.as_deref_mut(),
        service,
    )
    .await?;
    if tags.is_none() && detail.is_some_and(|d| d.rgb) {
        return Ok((detail, None));
    }
    // An EXT can supply pads D-H even when the DAT already has color.
    // Keep the first color cursor and select cues independently of it.
    let stem = path.len().saturating_sub(3);
    path.truncate(stem);
    path.push_str("EXT").map_err(|_| Error::NameTooLong)?;
    let (ext, extended) = companion(volume, &path, recording, visual, tags, service).await?;
    let pixels = detail
        .filter(|d| d.rgb)
        .or(ext.filter(|d| d.rgb))
        .or(detail)
        .or(ext);
    // As on desktop, only PCO2 makes the EXT authoritative. Even an
    // explicitly empty extended list clears the legacy defaults.
    let cues = match extended {
        Some(HotCueList::Extended(points)) => Some(points),
        _ => basic.map(HotCueList::points),
    };
    Ok((pixels, cues))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

    const MONO: &[u8] = b"PWV3\0\0\0\x18\0\0\0\x1c\0\0\0\x01\0\0\0\x04\0\0\0\0\x07\x30\x1e\x0a";
    const COLOR: &[u8] =
        b"PWV5\0\0\0\x18\0\0\0\x1e\0\0\0\x02\0\0\0\x03\0\x96\x03\x05\xe0\x7c\x1c\x40\x03\x88";

    fn file(header: u32, tags: &[&[u8]]) -> Vec<u8> {
        let mut data = b"PMAI".to_vec();
        data.extend(header.to_be_bytes());
        data.resize(usize::try_from(header).expect("header"), 0);
        for tag in tags {
            data.extend_from_slice(tag);
        }
        let size = u32::try_from(data.len()).expect("file");
        data[8..12].copy_from_slice(&size.to_be_bytes());
        data
    }

    fn analyze(dat: &[u8], ext: &[u8]) -> (Option<Detail>, Option<HotCues>) {
        let files = [
            FileSpec {
                short: "ANLZ0000DAT",
                name: "",
                long: false,
                data: dat,
            },
            FileSpec {
                short: "ANLZ0000EXT",
                name: "",
                long: false,
                data: ext,
            },
        ];
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("FAT32");
            read(
                &mut volume,
                "/ANLZ0000.DAT".try_into().expect("fixture"),
                "A.wav",
                &mut Visual::default(),
                Some(&mut CueBytes::new()),
                &mut async |_| Ok(()),
            )
            .await
            .expect("read")
        })
    }

    fn choose(dat: &[u8], ext: &[u8]) -> Detail {
        analyze(dat, ext).0.expect("detail")
    }

    // PCP2 entries include variable-length comments. Vary the length
    // to exercise the join between two USB sectors.
    fn list(extended: bool, records: &[(u32, u8, u32)], length: u32) -> Vec<u8> {
        let (tag, header, count, entry, kind, time) = if extended {
            (b"PCO2", 20_u32, 16..18, b"PCP2", 16, 20..24)
        } else {
            (b"PCOB", 24_u32, 18..20, b"PCPT", 28, 32..36)
        };
        let mut bytes = tag.to_vec();
        bytes.extend(header.to_be_bytes());
        bytes.resize(usize::try_from(header).expect("header"), 0);
        bytes[15] = 1;
        bytes[count].copy_from_slice(&u16::try_from(records.len()).expect("count").to_be_bytes());
        for &(slot, point, ms) in records {
            let mut record = vec![0; usize::try_from(length).expect("test length")];
            record[..4].copy_from_slice(entry);
            record[7] = u8::try_from(kind).expect("entry header");
            record[8..12].copy_from_slice(&length.to_be_bytes());
            record[12..16].copy_from_slice(&slot.to_be_bytes());
            record[kind] = point;
            record[time.clone()].copy_from_slice(&ms.to_be_bytes());
            bytes.extend(record);
        }
        let size = u32::try_from(bytes.len()).expect("tag");
        bytes[8..12].copy_from_slice(&size.to_be_bytes());
        bytes
    }

    #[test]
    fn extended_hot_loops_and_sparse_points_override_dat_even_with_color_detail() {
        let dat = file(12, &[COLOR, &list(false, &[(2, 1, 19)], 56)]);
        let extended = list(true, &[(8, 2, 1500), (1, 1, 0)], 600);
        let mut memory = list(true, &[(3, 1, 200)], 88);
        memory[15] = 0;
        for prefix in [465, 491, 499, 500, 511] {
            let ext = file(prefix, &[&extended, &memory]);
            let (detail, points) = analyze(&dat, &ext);
            assert!(detail.expect("DAT color").rgb);
            assert_eq!(
                points.expect("extended"),
                [Some(0), None, None, None, None, None, None, Some(1500)]
            );
        }
        assert_eq!(
            analyze(&dat, &file(12, &[&list(true, &[], 88)])).1,
            Some([None; 8])
        );
        assert_eq!(
            analyze(&dat, &file(12, &[&memory])).1.expect("DAT")[1],
            Some(19)
        );
    }

    #[test]
    fn a_cue_bank_does_not_require_a_waveform_or_a_dat() {
        let blank = file(12, &[]);
        let legacy = file(12, &[&list(false, &[(2, 1, 700)], 56)]);
        let ext = file(12, &[&list(true, &[(4, 1, 800)], 88)]);
        let (detail, points) = analyze(&blank, &ext);
        assert!(detail.is_none());
        assert_eq!(points.expect("EXT")[3], Some(800));
        assert_eq!(analyze(&legacy, &blank).1.expect("DAT")[1], Some(700));
        assert_eq!(analyze(&blank, &legacy).1, None);
    }

    #[test]
    fn corrupt_or_misdirected_ext_cannot_erase_valid_dat_cues() {
        let dat = file(12, &[MONO, &list(false, &[(3, 1, 2300)], 56)]);
        let valid = list(true, &[(1, 1, 1000)], 88);
        let wrong_path = b"PPTH\0\0\0\x10\0\0\0\x1e\0\0\0\x0e\0/\0B\0.\0w\0a\0v\0\0";
        for ext in [
            file(12, &[&valid, wrong_path]),
            file(12, &[&valid, &valid]),
            file(12, &[&list(true, &[(1, 1, 0), (1, 1, 1)], 88)]),
            file(12, &[&list(true, &[(1, 1, 0)], 7200)]),
            file(12, &[&valid, b"bad"]),
        ] {
            let (waveform, points) = analyze(&dat, &ext);
            assert!(waveform.is_some());
            assert_eq!(points.expect("DAT")[2], Some(2300));
        }
        let ext = file(12, &[COLOR, &valid, &valid]);
        let (detail, points) = analyze(&file(12, &[]), &ext);
        assert!(detail.expect("valid waveform").rgb);
        assert_eq!(points, None);
    }

    #[test]
    fn color_detail_wins_even_when_its_header_or_first_word_crosses_sectors() {
        let dat = file(12, &[MONO]);
        for (prefix, sector, skip) in [
            (487, 0, 511),  // only the high byte of column zero fits
            (488, 512, 0),  // payload starts on the next sector
            (494, 512, 6),  // split column count
            (498, 512, 10), // split entry width
        ] {
            let detail = choose(&dat, &file(prefix, &[COLOR]));
            assert!(detail.rgb);
            assert_eq!(
                (detail.anchor.position(), detail.skip, detail.columns),
                (sector, skip, 3)
            );
        }
        for tags in [[MONO, COLOR], [COLOR, MONO]] {
            let detail = choose(&file(12, &[]), &file(12, &tags));
            assert!(detail.rgb);
            assert_eq!(detail.columns, 3);
        }
    }

    #[test]
    fn invalid_or_duplicate_color_detail_keeps_the_monochrome_cursor() {
        let dat = file(12, &[MONO]);
        for (index, value) in [(7, 23), (15, 1), (19, 4), (16, 128)] {
            let mut bad = COLOR.to_vec();
            bad[index] = value;
            let detail = choose(&file(12, &[]), &file(12, &[MONO, &bad]));
            assert!(!detail.rgb);
            assert_eq!((detail.skip, detail.columns), (36, 4));
        }
        let duplicate = file(12, &[COLOR, COLOR]);
        let mut truncated = file(12, &[COLOR]);
        truncated.pop();
        for ext in [duplicate, truncated] {
            let detail = choose(&dat, &ext);
            assert!(!detail.rgb);
            assert_eq!((detail.skip, detail.columns), (36, 4));
        }
    }

    #[test]
    fn only_follow_primary_analysis_inside_the_export() {
        assert!(path("PIONEER/USBANLZ/A/ANLZ0001.dat").is_some());
        for name in [
            "PIONEER/USBANLZ/../ANLZ0001.DAT",
            "/Music/ANLZ0001.DAT",
            "/PIONEER/USBANLZ/ANLZ0001.EXT",
            "/PIONEER/USBANLZ/ANLZ000x.DAT",
        ] {
            assert!(path(name).is_none());
        }
    }

    #[test]
    fn a_damaged_extension_preserves_the_valid_preview() {
        let dat = b"PMAI\0\0\0\x0c\0\0\0$\
                     PWAV\0\0\0\x14\0\0\0\x18\0\0\0\x04\0\0\0\0\x01\x22\x1f\x10";
        let ext = b"PMAI\0\0\0\x0c\0\0\0(\
                     PWV3\0\0\0\x18\0\0\0\x1c\0\0\0\x01\0\0\0\x04\0\0\0\0\x07\x30\x1e\x0a";
        for data in [ext.as_slice(), &ext[..38]] {
            let files = [
                FileSpec {
                    short: "ANLZ0000DAT",
                    name: "",
                    long: false,
                    data: dat,
                },
                FileSpec {
                    short: "ANLZ0000EXT",
                    name: "",
                    long: false,
                    data,
                },
            ];
            embassy_futures::block_on(async {
                let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                    .await
                    .expect("FAT32");
                let mut visual = Visual::default();
                let path = "/ANLZ0000.DAT".try_into().expect("fixture");
                let (detail, _) = read(
                    &mut volume,
                    path,
                    "A.wav",
                    &mut visual,
                    Some(&mut CueBytes::new()),
                    &mut async |_| Ok(()),
                )
                .await
                .expect("read");
                assert_eq!(visual.overview.as_slice(), &[1, 34, 31, 16]);
                if data.len() == ext.len() {
                    let detail = detail.expect("PWV3");
                    assert_eq!(
                        (detail.anchor.position(), detail.skip, detail.columns),
                        (0, 36, 4)
                    );
                } else {
                    assert!(detail.is_none());
                }
            });
        }
    }
}
