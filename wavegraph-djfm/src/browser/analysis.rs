//! Stream the two standard monochrome waveforms associated with a catalog
//! row. Keep the PWAV overview and a FAT cursor at the PWV3 payload.
//! See the rekordbox ANLZ format notes linked from wavegraph_media::anlz.
use super::Visual;
use core::cell::Cell;
use fm1_fat32::{BlockDevice, Error, File, Volume};
use wavegraph_media::{ExportPath, anlz};

pub(super) type Path = heapless::String<128>;

/// The first slice of a PWV3 payload may start partway through a
/// sector. Keeping its starting cursor makes CUE independent of the
/// preceding tags and of the length of the FAT chain.
#[derive(Clone, Copy)]
pub(crate) struct Detail {
    pub anchor: File,
    pub skip: usize,
    pub columns: u32,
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
    service: &mut impl AsyncFnMut(&mut Volume<D>) -> Result<(), Error<D::Error>>,
) -> Result<Option<Detail>, Error<D::Error>> {
    let mut file = match volume.open_file(path).await {
        Ok(file) if file.size() <= 4 * 1024 * 1024 => file,
        Err(Error::Device(error)) => return Err(Error::Device(error)),
        _ => return Ok(None),
    };

    // Decode into scratch space first. An invalid tag late in the file
    // must not publish a partial trace or erase a good DAT overview.
    let mut overview = heapless::Vec::<u8, 400>::new();
    let mut detail: Option<Detail> = None;
    let mut contiguous = true;
    let sector = Cell::new((file, 0_usize));
    let mut tempo = 0;
    let mut fits = true;
    let mut expected = recording.trim_start_matches('/').encode_utf16();
    let mut first = true;
    let mut valid = true;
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
            anlz::Event::Detail(bytes) => {
                // The streaming parser lends slices of the current
                // refill. Check their extent before using the relative
                // address as an offset. Multiple disjoint PWV3 tags
                // must never cause the player to read a tag as audio.
                let (anchor, base) = sector.get();
                let skip = bytes.as_ptr().addr().wrapping_sub(base);
                if skip.saturating_add(bytes.len()) > 512 {
                    contiguous = false;
                    return;
                }
                let run = detail.get_or_insert(Detail {
                    anchor,
                    skip,
                    columns: 0,
                });
                let offset = |cursor: File, n: usize| {
                    cursor
                        .position()
                        .saturating_add(u64::try_from(n).expect("sector offset"))
                };
                contiguous &= offset(run.anchor, run.skip).saturating_add(u64::from(run.columns))
                    == offset(anchor, skip);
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
        _ => return Ok(None),
    }
    if fits && !overview.is_empty() && visual.overview.is_empty() {
        visual.overview = overview;
    }
    if visual.bpm == 0 {
        visual.bpm = tempo;
    }
    Ok(if contiguous { detail } else { None })
}

pub(crate) async fn read<D: BlockDevice>(
    volume: &mut Volume<D>,
    mut path: Path,
    recording: &str,
    visual: &mut Visual,
    service: &mut impl AsyncFnMut(&mut Volume<D>) -> Result<(), Error<D::Error>>,
) -> Result<Option<Detail>, Error<D::Error>> {
    let detail = companion(volume, &path, recording, visual, service).await?;
    if detail.is_none() {
        // The validated suffix is three ASCII bytes in either spelling.
        let stem = path.len().saturating_sub(3);
        path.truncate(stem);
        path.push_str("EXT").map_err(|_| Error::NameTooLong)?;
        return companion(volume, &path, recording, visual, service).await;
    }
    Ok(detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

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
                let detail = read(&mut volume, path, "A.wav", &mut visual, &mut async |_| {
                    Ok(())
                })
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
