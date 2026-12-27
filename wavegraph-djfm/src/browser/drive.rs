//! Observe the FAT label during mount.
//! The last successfully mounted drive never supplies data to its successor.

use core::cell::Cell;
use fm1_fat32::{BLOCK_SIZE, BlockDevice, Error, Volume};
use heapless::String;

/// FAT directory iteration hides volume IDs. Inspect the blocks already
/// requested for mounting and reading the root, without extra USB traffic.
#[derive(Default)]
pub(super) struct Label {
    mounted: Cell<bool>,
    pub(super) serial: Cell<Option<u32>>,
    raw: Cell<[u8; 11]>,
}

struct Observed<'a, D> {
    device: D,
    label: &'a Label,
    remaining: u8,
    next: Option<u32>,
}

impl Label {
    pub(super) async fn mount<D: BlockDevice>(
        &self,
        device: D,
    ) -> Result<Volume<impl BlockDevice<Error = D::Error>>, Error<D::Error>> {
        let volume = Volume::mount(Observed {
            device,
            label: self,
            remaining: 0,
            next: None,
        })
        .await?;
        self.mounted.set(true);
        Ok(volume)
    }

    /// FAT pads the 11-byte OEM name with spaces. Render one LCD cell per
    /// byte, using the generic drive caption for blank or default labels.
    pub(super) fn name(&self) -> String<11> {
        let raw = self.raw.get();
        let mut name = String::new();
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        for &b in raw[..end].trim_ascii() {
            let _ = name.push(if b.is_ascii_graphic() || b == b' ' {
                char::from(b)
            } else {
                '?'
            });
        }
        if name.eq_ignore_ascii_case("NO NAME") {
            name.clear();
        }
        name
    }
}

impl<D: BlockDevice> BlockDevice for Observed<'_, D> {
    type Error = D::Error;

    async fn num_blocks(&mut self) -> Result<u32, Self::Error> {
        self.device.num_blocks().await
    }

    async fn read_block(
        &mut self,
        block: u32,
        dst: &mut [u8; BLOCK_SIZE],
    ) -> Result<(), Self::Error> {
        self.device.read_block(block, dst).await?;

        // In sdmmc-async 0.3, the last block fetched by Volume::mount is
        // the validated boot sector, including for MBR and backup boots.
        // Microsoft FAT specification, FAT32 BPB: 0x29 at BS_BootSig
        // enables the BS_VolLab field. BPB_SecPerClus bounds the root scan.
        if !self.label.mounted.get() {
            // The extended FAT32 boot record carries a serial at bytes
            // 67..71. Every probe replaces it, even an unlabelled backup.
            self.label.serial.set(
                matches!(dst[66], 0x28 | 0x29)
                    .then(|| u32::from_le_bytes([dst[67], dst[68], dst[69], dst[70]]))
                    .filter(|&id| id != 0 && id != u32::MAX),
            );
            let mut raw = [0; 11];
            if dst[66] == 0x29 {
                raw.copy_from_slice(&dst[71..82]);
            }
            self.label.raw.set(raw);
            self.remaining = dst[13];
        } else if self.remaining != 0 {
            // Catalog::mount starts with a root lookup. Only follow its
            // consecutive sectors within the first root cluster. In
            // particular, never interpret file bytes as a directory entry.
            if self.next.is_some_and(|next| next != block) {
                self.remaining = 0;
                return Ok(());
            }
            self.next = block.checked_add(1);
            self.remaining = self.remaining.saturating_sub(1);

            // A live ATTR_VOLUME_ID entry supersedes a stale boot label.
            // Deleted entries (0xe5) and long names (0x0f) are not labels.
            for entry in dst.as_chunks::<32>().0 {
                if entry[0] == 0 {
                    self.remaining = 0;
                    break;
                }
                if entry[0] != 0xe5 && entry[11] == 0x08 {
                    let mut raw = [0; 11];
                    raw.copy_from_slice(&entry[..11]);
                    self.label.raw.set(raw);
                    self.remaining = 0;
                    break;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::{Browser, Catalog};
    use sdmmc_async::testing::{RamCard, fat32_image};

    // Use the real mount and catalog lookup order, including partition
    // detection, and verify that the volume ID never becomes a file row.
    fn read(image: Vec<u8>) -> String<11> {
        embassy_futures::block_on(async {
            let label = Label::default();
            let mut volume = label.mount(RamCard::new(image)).await.expect("volume");
            let mut catalog = Catalog::new();
            let mut browser = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("root");
            browser.volume = label.name();
            let page = browser.view();
            assert!(page.items.is_empty());
            page.volume
        })
    }

    #[test]
    fn root_volume_id_overrides_the_boot_label() {
        for mbr in [false, true] {
            let mut image = fat32_image(mbr, &[]);
            assert_eq!(read(image.clone()), "SDMMC");
            // In this fixture the first cluster follows 32 reserved
            // sectors and two 8-sector FATs. A partition starts at 32.
            let root = if mbr {
                80 * BLOCK_SIZE
            } else {
                48 * BLOCK_SIZE
            };
            let entries = &mut image[root..];
            entries[0] = 0xe5;
            entries[11] = 8;
            entries[32] = 0x41;
            entries[43] = 15;
            entries[64..75].copy_from_slice(b"MY MUSIC   ");
            entries[75] = 8;
            assert_eq!(read(image), "MY MUSIC");
        }
    }

    #[test]
    fn unnamed_volumes_request_the_default_caption() {
        let mut image = fat32_image(false, &[]);
        image[71..82].copy_from_slice(b"NO NAME    ");
        assert!(read(image.clone()).is_empty());
        image[71..82].copy_from_slice(b"MYMUSIC    ");
        image[66] = 0;
        assert!(read(image).is_empty());
    }

    #[test]
    fn use_the_validated_backup_instead_of_a_broken_boot_sector() {
        let mut image = fat32_image(true, &[]);
        // A zero sectors-per-cluster breaks geometry. sdmmc-async then
        // tries the backup six sectors into the same partition.
        let primary = 32 * BLOCK_SIZE;
        image[primary + 13] = 0;
        image[primary + 71..primary + 82].copy_from_slice(b"STALE      ");
        assert_eq!(read(image), "SDMMC");
    }

    #[test]
    fn serial_follows_the_selected_boot_sector_and_rejects_placeholders() {
        for serial in [0, 0x1234_5678, u32::MAX] {
            let mut image = fat32_image(true, &[]);
            let boot = 32 * BLOCK_SIZE;
            image[boot + 13] = 0;
            let backup = 38 * BLOCK_SIZE;
            image[backup + 66] = 0x29;
            image[backup + 67..backup + 71].copy_from_slice(&serial.to_le_bytes());
            embassy_futures::block_on(async {
                let label = Label::default();
                let _volume = label.mount(RamCard::new(image)).await.expect("backup");
                let expected = (serial == 0x1234_5678).then_some(serial);
                assert_eq!(label.serial.get(), expected);
            });
        }
    }
}
