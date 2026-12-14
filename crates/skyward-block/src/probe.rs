//! What a partition holds now: the filesystem on it, which need not be the
//! one the phone's own table names for it. blkid names the filesystems it
//! knows; erofs, which the ramdisk's blkid does not know, is read by the
//! erofs tools the ramdisk carries.

use crate::tools;
use anyhow::Result;
use std::path::Path;

/// blkid is one of the commands in the ramdisk's box of them, which takes
/// the name of the one to run.
const BOX: &str = "toybox";
const BLKID: &str = "blkid";

/// What reads an erofs superblock, ending well only on one.
const DUMP_EROFS: &str = "dump.erofs";
const EROFS: &str = "erofs";

/// The filesystem on `device`; none where it holds nothing known, which is
/// how a partition reads after it has been discarded.
pub fn filesystem(device: &Path) -> Result<Option<String>> {
    let path = tools::path(device)?;
    let ran = tools::find(BOX)?.run(&[BLKID.to_string(), path.clone()])?;
    if let Some(named) = named(&ran.said) {
        return Ok(Some(named));
    }
    if let Some(fat) = fat_kind(device) {
        return Ok(Some(fat.to_string()));
    }
    let erofs = tools::find(DUMP_EROFS)?.run(&[path])?;
    Ok((erofs.status == 0).then(|| EROFS.to_string()))
}

/// The FAT, exFAT or NTFS a USB drive or an SD card holds, which the
/// ramdisk's blkid does not know all of, read off its boot sector as
/// blkid reads it.
fn fat_kind(device: &Path) -> Option<&'static str> {
    use std::io::Read;
    let mut sector = [0u8; 512];
    std::fs::File::open(device).ok()?.read_exact(&mut sector).ok()?;
    boot_sector_kind(&sector)
}

/// What a boot sector says its filesystem is: exFAT and NTFS by the name
/// after the jump, FAT by the name in its extended boot record, FAT32's
/// further along than FAT12's and FAT16's.
fn boot_sector_kind(sector: &[u8; 512]) -> Option<&'static str> {
    if sector[510..512] != [0x55, 0xAA] {
        return None;
    }
    match &sector[3..11] {
        b"EXFAT   " => return Some("exfat"),
        b"NTFS    " => return Some("ntfs"),
        _ => {}
    }
    (sector[82..87] == *b"FAT32" || sector[54..57] == *b"FAT").then_some("vfat")
}

/// The filesystem blkid names in a line such as
/// `/dev/block/dm-8: LABEL="data" UUID="…" TYPE="f2fs"`.
fn named(said: &str) -> Option<String> {
    said.split_whitespace().find_map(|field| {
        let value = field.strip_prefix("TYPE=")?.trim_matches('"');
        (!value.is_empty()).then(|| value.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fat_exfat_and_ntfs_are_told_by_their_boot_sector() {
        let mut sector = [0u8; 512];
        sector[510..].copy_from_slice(&[0x55, 0xAA]);
        assert_eq!(boot_sector_kind(&sector), None);
        sector[3..11].copy_from_slice(b"EXFAT   ");
        assert_eq!(boot_sector_kind(&sector), Some("exfat"));
        sector[3..11].copy_from_slice(b"MSDOS5.0");
        sector[82..90].copy_from_slice(b"FAT32   ");
        assert_eq!(boot_sector_kind(&sector), Some("vfat"));
        sector[510] = 0;
        assert_eq!(boot_sector_kind(&sector), None, "no boot sector");
    }

    #[test]
    fn the_filesystem_is_read_off_the_line_blkid_prints() {
        assert_eq!(named("/dev/block/dm-8: TYPE=\"f2fs\"\n").as_deref(), Some("f2fs"));
        assert_eq!(named("/dev/block/dm-9: LABEL=\"metadata\" UUID=\"2d0f\" TYPE=\"ext4\"").as_deref(), Some("ext4"));
    }

    #[test]
    fn a_partition_blkid_makes_nothing_of_holds_no_filesystem_it_knows() {
        assert_eq!(named(""), None, "a partition it says nothing about");
        assert_eq!(named("/dev/block/dm-8: PTTYPE=\"dos\""), None, "a partition table is not a filesystem");
    }
}
