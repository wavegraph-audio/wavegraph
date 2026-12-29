//! Check continuity of a read-only FAT32 volume across USB connections.
//! Keep evidence from the mount and the live streams, then read the same
//! sectors directly from the candidate drive before resuming the caller.
//! This detects accidental swaps. Clones, changes outside the sample, and
//! checksum collisions can still pass. The caller also checks capacity.

use fm1_fat32::{BLOCK_SIZE, BlockDevice};

// Mount reads sector zero, possibly a partition boot sector and a backup,
// then the root. Keep those and the next few reads permanently. Limit the
// recent window too, so verification costs at most twelve sector reads.
const FIXED: usize = 6;
const TOTAL: usize = FIXED + 6;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Sector {
    block: u32,
    sum: u32,
    mixed: u32,
}

impl Sector {
    fn new(block: u32, data: &[u8; BLOCK_SIZE]) -> Self {
        // Process 128 little-endian words with native 32-bit arithmetic.
        // Rotation by seven visits all 32 bit positions before repeating.
        // Track the sequence of partial sums as well, so a pair of changes
        // that cancel in the final sum can still change the second word.
        let (mut sum, mut mixed) = (0_u32, 0_u32);
        for &word in data.as_chunks::<4>().0 {
            sum = sum.wrapping_add(u32::from_le_bytes(word)).rotate_left(7);
            mixed = mixed.wrapping_add(sum).rotate_left(13);
        }
        Self { block, sum, mixed }
    }
}

/// One logical mount, including its expected root sector on the physical disk.
#[derive(Default)]
pub(super) struct Medium {
    sectors: [Sector; TOTAL],
    used: usize,
    next: usize,
    partition: u32,
    data_start: u32,
    #[cfg(feature = "usb-queue")]
    cluster: u8,
    #[cfg(feature = "usb-queue")]
    volume_end: u32,
    root: Option<u32>,
    confirmed: bool,
    changed: bool,
}

const _: () = assert!(size_of::<Medium>() < 350);

impl Medium {
    /// Restrict read-ahead to the cluster area once the layout is known.
    /// A zero boundary leaves the sequential heuristic unchanged.
    pub fn may_prefetch(&self, block: u32) -> bool {
        block >= self.data_start
    }

    // The two decks share one staged successor. Even on a contiguous
    // file, the other deck can evict it at the next packet boundary.
    // Queue a second run only when this packet will cross into it.
    #[cfg(feature = "usb-queue")]
    pub fn may_pair(&self, block: u32, pcm: Option<crate::stream::PcmDemand>) -> bool {
        pcm.is_some_and(|packet| {
            self.same_cluster(block, 16) && packet.needs_next(block, self.data_start)
        })
    }

    #[cfg(feature = "usb-queue")]
    pub fn same_cluster(&self, block: u32, count: u32) -> bool {
        let n = u32::from(self.cluster);
        self.identifiable()
            && !self.changed
            && self.data_start != 0
            && block
                .checked_add(count)
                .is_some_and(|end| end <= self.volume_end)
            && block
                .checked_sub(self.data_start)
                .and_then(|offset| offset.checked_rem(n))
                .is_some_and(|k| count <= n.saturating_sub(k))
    }

    /// Observe only successfully returned sectors. A reread cannot replace
    /// the original evidence or advance the recent window by itself.
    pub fn record(&mut self, block: u32, data: &[u8; BLOCK_SIZE]) {
        let sector = Sector::new(block, data);
        if let Some(old) = self.sectors[..self.used].iter().find(|s| s.block == block) {
            self.changed |= *old != sector;
            return;
        }

        // The FAT reader begins at LBA zero, directly on a boot sector or
        // at the MBR. In either layout it may then use the backup six
        // sectors past the primary. The root stays relative to the primary.
        if self.used < FIXED && !self.confirmed {
            if self.used == 0 && root_offset(data).is_none() {
                self.partition = first_partition(data).unwrap_or(0);
            }
            if block == self.partition || self.partition.checked_add(6) == Some(block) {
                self.data_start = data_offset(data)
                    .and_then(|offset| self.partition.checked_add(offset))
                    .unwrap_or(0);
                #[cfg(feature = "usb-queue")]
                {
                    self.cluster = data[13];
                    let total = u32::from_le_bytes([data[32], data[33], data[34], data[35]]);
                    self.volume_end = self.partition.checked_add(total).unwrap_or(0);
                }
                self.root = root_offset(data).and_then(|offset| self.partition.checked_add(offset));
            } else if self.root == Some(block) {
                self.confirmed = true;
            }
        }

        // Once the fixed sample is complete, replace only the oldest
        // recent sector. No allocation or shifting on the streaming path.
        self.sectors[self.next] = sector;
        self.next = self.next.saturating_add(1);
        self.used = self.used.max(self.next);
        if self.next == TOTAL {
            self.next = FIXED;
        }
    }

    /// No cursors can resume until we have seen both a serial-bearing
    /// FAT32 boot sector and its corresponding root directory.
    pub fn identifiable(&self) -> bool {
        self.confirmed && self.sectors[0].block == 0
    }

    /// Read through the new physical session, bypassing every old cache.
    /// A transport error is retryable. Insufficient or contradictory
    /// evidence requires a new mount without reusing the old cursors.
    pub async fn matches<D: BlockDevice>(
        &self,
        drive: &mut D,
        scratch: &mut [u8; BLOCK_SIZE],
    ) -> Result<bool, D::Error> {
        if !self.identifiable() || self.changed {
            return Ok(false);
        }
        for &expected in &self.sectors[..self.used] {
            drive.read_block(expected.block, scratch).await?;
            if Sector::new(expected.block, scratch) != expected {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Follow the same four primary partition entries as sdmmc-async 0.3.
/// Type is byte four, and the absolute starting LBA occupies bytes 8..12.
fn first_partition(mbr: &[u8; BLOCK_SIZE]) -> Option<u32> {
    if mbr[510..] != [0x55, 0xaa] {
        return None;
    }
    for entry in mbr[446..510].as_chunks::<16>().0 {
        let first = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]);
        if first != 0 && matches!(entry[4], 0x04 | 0x06 | 0x07 | 0x0b | 0x0c | 0x0e) {
            return Some(first);
        }
    }
    None
}

/// Microsoft FAT specification, FAT32 BIOS parameter block and directory
/// structure. Use the filesystem's own mount for full geometry validation.
fn data_offset(boot: &[u8; BLOCK_SIZE]) -> Option<u32> {
    if boot[510..] != [0x55, 0xaa]
        || boot[11..13] != [0, 2]
        || !boot[13].is_power_of_two()
        || boot[17..19] != [0; 2]
        || boot[22..24] != [0; 2]
    {
        return None;
    }

    // Cluster 2 starts after BPB_RsvdSecCnt reserved sectors and
    // BPB_NumFATs copies of the BPB_FATSz32-sector allocation table.
    let reserved = u32::from(u16::from_le_bytes([boot[14], boot[15]]));
    let copies = u32::from(boot[16]);
    let size = u32::from_le_bytes([boot[36], boot[37], boot[38], boot[39]]);
    if reserved == 0 || copies == 0 || size == 0 {
        return None;
    }
    reserved.checked_add(copies.checked_mul(size)?)
}

fn root_offset(boot: &[u8; BLOCK_SIZE]) -> Option<u32> {
    // Only a boot sector with a usable serial can establish identity.
    // Both the serial and label participate in the full sector checksum.
    if !matches!(boot[66], 0x28 | 0x29) || boot[67..71] == [0; 4] || boot[67..71] == [0xff; 4] {
        return None;
    }

    // Each cluster before the root adds BPB_SecPerClus sectors.
    let data = data_offset(boot)?;
    let root = u32::from_le_bytes([boot[44], boot[45], boot[46], boot[47]]);
    data.checked_add(root.checked_sub(2)?.checked_mul(u32::from(boot[13]))?)
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "Fixed FAT fixture offsets.")]
mod tests {
    use super::*;
    use core::convert::Infallible;
    use embassy_futures::block_on;
    use fm1_fat32::Volume;
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

    struct Observed {
        card: RamCard,
        medium: Medium,
    }

    impl BlockDevice for Observed {
        type Error = Infallible;

        async fn num_blocks(&mut self) -> Result<u32, Infallible> {
            self.card.num_blocks().await
        }

        async fn read_block(
            &mut self,
            block: u32,
            data: &mut [u8; BLOCK_SIZE],
        ) -> Result<(), Infallible> {
            self.card.read_block(block, data).await?;
            self.medium.record(block, data);
            Ok(())
        }
    }

    // Let the real filesystem choose both the boot sector and the first
    // root read. A sector repeated by its cache must not count twice.
    fn mount(image: Vec<u8>) -> Observed {
        block_on(async {
            let drive = Observed {
                card: RamCard::new(image),
                medium: Medium::default(),
            };
            let mut volume = Volume::mount(drive).await.expect("mount");
            let mut root = volume.open_root();
            let _ = volume.next_entry(&mut root).await.expect("directory");
            volume.into_device()
        })
    }

    fn accepts(medium: &Medium, image: Vec<u8>) -> bool {
        block_on(medium.matches(&mut RamCard::new(image), &mut [0; BLOCK_SIZE]))
            .expect("readable card")
    }

    #[test]
    fn same_capacity_cannot_hide_a_changed_serial_name_or_directory() {
        for mbr in [false, true] {
            for backup in [false, true] {
                let mut image = fat32_image(mbr, &[]);
                let base = if mbr { 32 * BLOCK_SIZE } else { 0 };
                let boot = if backup {
                    image[base + 13] = 0;
                    base + 6 * BLOCK_SIZE
                } else {
                    base
                };
                let drive = mount(image.clone());
                assert!(drive.medium.identifiable());
                assert!(accepts(&drive.medium, image.clone()));

                // The fixture has 32 reserved sectors, two 8-sector FATs,
                // and the root at cluster 2, immediately after both FATs.
                let first = if mbr { 80 } else { 48 };
                assert!(!drive.medium.may_prefetch(first - 1));
                assert!(drive.medium.may_prefetch(first));
                for offset in [boot + 67, boot + 71, base + 48 * BLOCK_SIZE] {
                    image[offset] ^= 1;
                    assert!(!accepts(&drive.medium, image.clone()));
                    image[offset] ^= 1;
                }
            }
        }
    }

    #[test]
    fn no_resume_on_a_partial_mount_or_missing_serial() {
        let mut image = fat32_image(false, &[]);
        let mut medium = Medium::default();
        let boot = image.first_chunk().expect("boot sector");
        for _ in 0..TOTAL {
            medium.record(0, boot);
        }
        assert!(!medium.identifiable());
        assert!(!accepts(&medium, image.clone()));
        image[67..71].fill(0);
        let drive = mount(image.clone());
        assert!(!drive.medium.may_prefetch(47));
        assert!(!drive.medium.identifiable());
        assert!(!accepts(&drive.medium, image));
    }

    #[test]
    fn streaming_wrap_preserves_mount_and_tests_the_last_byte_of_audio() {
        let file = FileSpec {
            name: "TEST.WAV",
            short: "TEST    WAV",
            long: false,
            data: &[0x41; 24 * BLOCK_SIZE],
        };
        let mut image = fat32_image(true, &[file]);
        let mut drive = mount(image.clone());
        let mut scratch = [0; BLOCK_SIZE];
        // The first file occupies clusters 3 through 26, after root LBA 80.
        for block in 81..=104 {
            block_on(drive.read_block(block, &mut scratch)).expect("audio");
        }
        assert!(accepts(&drive.medium, image.clone()));
        for offset in [446, 80 * BLOCK_SIZE, 105 * BLOCK_SIZE - 1] {
            image[offset] ^= 1;
            assert!(!accepts(&drive.medium, image.clone()));
            image[offset] ^= 1;
        }

        // A contradictory reread within the same mount cannot silently
        // establish a new identity for the already buffered audio.
        scratch[0] ^= 1;
        drive.medium.record(104, &scratch);
        assert!(!accepts(&drive.medium, image));
    }
}
