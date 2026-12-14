//! USB drives plugged into the phone's port, and SD cards in its slot:
//! found among the kernel's disks by the bus they hang from, and shown read
//! only for the files on them to be read.

use crate::mount;
use anyhow::{bail, Context, Result};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// Where the kernel lists its disks, each a link to the device it is.
const SYS_BLOCK: &str = "/sys/block";

/// Where ueventd makes the nodes of disks and partitions.
const DEV_BLOCK: &str = "/dev/block";

/// The filesystems a USB drive may hold, in the order they are tried, with
/// what each is mounted with to give names as the drive keeps them: FAT
/// and exFAT keep long names in UTF-16, which the kernel otherwise turns
/// into a code page without Chinese.
const FILESYSTEMS: [(&str, &str); 5] =
    [("vfat", "utf8"), ("exfat", "iocharset=utf8"), ("ntfs3", "iocharset=utf8"), ("ext4", ""), ("f2fs", "")];

/// Where the kernel lists the controllers of eMMC storage and SD cards.
const SYS_MMC_HOST: &str = "/sys/class/mmc_host";

/// A USB drive or an SD card as the kernel lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    /// The disk's name, such as `sdg` or `mmcblk1`.
    pub disk: String,
    /// Its partitions by name, each with its size in bytes.
    pub parts: Vec<(String, u64)>,
}

impl Drive {
    /// Whether ueventd has made the nodes of the disk and its partitions,
    /// which come a moment after the kernel lists them.
    pub fn ready(&self) -> bool {
        std::iter::once(&self.disk).chain(self.parts.iter().map(|(name, _)| name)).all(|name| Path::new(DEV_BLOCK).join(name).exists())
    }

    /// What to show of the drive, in the order it is tried: its partitions,
    /// the largest first, or the whole disk for a drive formatted without
    /// a partition table.
    pub fn candidates(&self) -> Vec<&str> {
        if self.parts.is_empty() {
            return vec![&self.disk];
        }
        let mut parts: Vec<&(String, u64)> = self.parts.iter().collect();
        parts.sort_by_key(|&(_, size)| std::cmp::Reverse(*size));
        parts.into_iter().map(|(name, _)| name.as_str()).collect()
    }
}

impl Drive {
    /// The device of what is shown of the drive, or would be: its largest
    /// partition, or the whole disk where it has none.
    pub fn device(&self) -> PathBuf {
        Path::new(DEV_BLOCK).join(self.candidates()[0])
    }
}

/// The USB drives plugged in that hold anything, by the names of their
/// disks. A drive pulled out while it is looked at is left out.
pub fn drives() -> Result<Vec<Drive>> {
    drives_in(Path::new(SYS_BLOCK))
}

fn drives_in(listed: &Path) -> Result<Vec<Drive>> {
    disks_in(listed, on_usb)
}

/// The SD cards in the phone's slot that hold anything, by the names of
/// their disks. A card taken out while it is looked at is left out.
pub fn sd_cards() -> Result<Vec<Drive>> {
    sd_cards_in(Path::new(SYS_BLOCK))
}

fn sd_cards_in(listed: &Path) -> Result<Vec<Drive>> {
    disks_in(listed, is_sd_card)
}

/// Whether the phone has a slot for an SD card: a controller of the kind
/// that drives eMMC storage and SD cards that does not drive the phone's
/// own eMMC storage. A slot with no card in it holds no card at all.
pub fn sd_slot() -> Result<bool> {
    sd_slot_in(Path::new(SYS_MMC_HOST))
}

fn sd_slot_in(hosts: &Path) -> Result<bool> {
    let Some(listed) = present(fs::read_dir(hosts)).with_context(|| format!("read {}", hosts.display()))? else { return Ok(false) };
    for host in listed {
        let host = host.with_context(|| format!("read {}", hosts.display()))?.path();
        let Some(cards) = present(fs::read_dir(&host)).with_context(|| format!("read {}", host.display()))? else { continue };
        let mut emmc = false;
        for card in cards {
            let card = card.with_context(|| format!("read {}", host.display()))?.path();
            emmc |= card_type(&card)?.as_deref() == Some("MMC");
        }
        if !emmc {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The kind of card the kernel found at `card`, such as `MMC` for eMMC
/// storage or `SD`; none for what is not a card.
fn card_type(card: &Path) -> Result<Option<String>> {
    let path = card.join("type");
    if !path.is_file() {
        return Ok(None);
    }
    let Some(text) = present(fs::read_to_string(&path)).with_context(|| format!("read {}", path.display()))? else { return Ok(None) };
    Ok(Some(text.trim().to_string()))
}

/// Whether a disk's device is an SD card: the kernel's card under it says
/// so, where the phone's own eMMC storage says `MMC`, and its boot and
/// RPMB areas, listed as disks of their own, are not cards.
fn is_sd_card(device: &Path) -> bool {
    let Some(card) = device.parent().and_then(Path::parent) else { return false };
    device.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("mmcblk")) && matches!(card_type(card), Ok(Some(t)) if t == "SD")
}

/// The disks listed in `listed` whose devices `keep` keeps, that hold
/// anything, with their partitions.
fn disks_in(listed: &Path, keep: fn(&Path) -> bool) -> Result<Vec<Drive>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(listed).with_context(|| format!("read {}", listed.display()))? {
        let link = entry.with_context(|| format!("read {}", listed.display()))?.path();
        let Some(device) = present(fs::canonicalize(&link)).with_context(|| format!("follow {}", link.display()))? else { continue };
        if !keep(&device) {
            continue;
        }
        // A card reader with no card in it is a disk of no size.
        let Some(size) = sectors(&device)? else { continue };
        if size == 0 {
            continue;
        }
        let Some(inside) = present(fs::read_dir(&device)).with_context(|| format!("read {}", device.display()))? else { continue };
        let mut parts = Vec::new();
        for entry in inside {
            let dir = entry.with_context(|| format!("read {}", device.display()))?.path();
            if !dir.join("partition").is_file() {
                continue;
            }
            let Some(size) = sectors(&dir)? else { continue };
            parts.push((name(&dir)?, size * 512));
        }
        parts.sort();
        found.push(Drive { disk: name(&link)?, parts });
    }
    found.sort_by(|a, b| a.disk.cmp(&b.disk));
    Ok(found)
}

/// Whether a disk's device hangs from a USB bus, `usb1` and the like, as a
/// drive plugged into the port does; the phone's own storage hangs from
/// its UFS controller.
fn on_usb(device: &Path) -> bool {
    device.components().any(|part| match part {
        Component::Normal(name) => name
            .to_str()
            .and_then(|n| n.strip_prefix("usb"))
            .is_some_and(|bus| !bus.is_empty() && bus.bytes().all(|b| b.is_ascii_digit())),
        _ => false,
    })
}

/// The size the kernel gives a disk or partition at `dir`, in 512-byte
/// sectors; none once it is gone.
fn sectors(dir: &Path) -> Result<Option<u64>> {
    let path = dir.join("size");
    let Some(text) = present(fs::read_to_string(&path)).with_context(|| format!("read {}", path.display()))? else { return Ok(None) };
    let sectors = text.trim().parse().with_context(|| format!("{} holds {text:?}", path.display()))?;
    Ok(Some(sectors))
}

fn name(path: &Path) -> Result<String> {
    Ok(path.file_name().with_context(|| format!("{} has no name", path.display()))?.to_string_lossy().into_owned())
}

/// What `r` holds, or nothing for what was gone when it was looked at.
fn present<T>(r: std::io::Result<T>) -> std::io::Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Show `drive`, a USB drive or an SD card, read only at `at`: the first of its partitions, or its
/// disk, that holds a filesystem the kernel reads. Gives the partition and
/// the filesystem shown.
pub fn mount(drive: &Drive, at: &Path) -> Result<(String, &'static str)> {
    fs::create_dir_all(at).with_context(|| format!("create {}", at.display()))?;
    let mut tried = Vec::new();
    for name in drive.candidates() {
        let device = Path::new(DEV_BLOCK).join(name);
        for (filesystem, own) in FILESYSTEMS {
            let options: Vec<String> = ["ro", "nosuid", "nodev", "noexec", own].map(str::to_string).into();
            match mount::mount(&device, at, filesystem, &options) {
                Ok(()) => return Ok((name.to_string(), filesystem)),
                Err(e) => tried.push(format!("{name} as {filesystem}: {}", e.root_cause())),
            }
        }
    }
    bail!("{} holds no filesystem the kernel reads: {}", drive.disk, tried.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A disk at `path` under `root`'s devices, with `sectors` and these
    /// partitions, each with its sectors, listed in `root`'s block folder
    /// as the kernel lists its disks.
    fn disk(root: &Path, path: &str, sectors: u64, parts: &[(&str, u64)]) {
        let dir = root.join("devices").join(path);
        fs::create_dir_all(dir.join("queue")).unwrap();
        fs::write(dir.join("size"), format!("{sectors}\n")).unwrap();
        for (k, (part, sectors)) in parts.iter().enumerate() {
            fs::create_dir_all(dir.join(part)).unwrap();
            fs::write(dir.join(part).join("partition"), format!("{}\n", k + 1)).unwrap();
            fs::write(dir.join(part).join("size"), format!("{sectors}\n")).unwrap();
        }
        let name = dir.file_name().unwrap().to_owned();
        fs::create_dir_all(root.join("block")).unwrap();
        symlink(&dir, root.join("block").join(name)).unwrap();
    }

    #[test]
    fn only_disks_on_a_usb_bus_that_hold_something_are_drives() {
        let root = std::env::temp_dir().join(format!("skyward-usb-{}", std::process::id()));
        disk(&root, "platform/soc/1d84000.ufshc/host0/target0:0:0/0:0:0:0/block/sda", 61_440_000, &[("sda1", 8), ("sda2", 2_048)]);
        disk(&root, "virtual/block/loop0", 2_048, &[]);
        let usb = "platform/soc/a600000.ssusb/a600000.dwc3/xhci-hcd.0.auto/usb1";
        disk(&root, &format!("{usb}/1-1/1-1:1.0/host1/target1:0:0/1:0:0:0/block/sdg"), 60_437_492, &[("sdg2", 60_000_000), ("sdg1", 409_600)]);
        disk(&root, &format!("{usb}/1-2/1-2:1.0/host2/target2:0:0/2:0:0:0/block/sdh"), 0, &[]);
        let found = drives_in(&root.join("block")).unwrap();
        let sdg = Drive { disk: "sdg".into(), parts: vec![("sdg1".into(), 409_600 * 512), ("sdg2".into(), 60_000_000 * 512)] };
        assert_eq!(found, [sdg], "the phone's storage, a loop device and an empty card reader are left out");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_sd_cards_are_cards_and_a_slot_is_a_host_without_emmc() {
        let root = std::env::temp_dir().join(format!("skyward-sd-{}", std::process::id()));
        let emmc = "platform/soc/c0c4000.sdhci/mmc_host/mmc0/mmc0:0001";
        disk(&root, &format!("{emmc}/block/mmcblk0"), 122_142_720, &[("mmcblk0p1", 2_048)]);
        disk(&root, &format!("{emmc}/block/mmcblk0/mmcblk0boot0"), 8_192, &[]);
        fs::write(root.join("devices").join(emmc).join("type"), "MMC\n").unwrap();
        let sd = "platform/soc/c084000.sdhci/mmc_host/mmc1/mmc1:aaaa";
        disk(&root, &format!("{sd}/block/mmcblk1"), 124_735_488, &[("mmcblk1p1", 124_727_296)]);
        fs::write(root.join("devices").join(sd).join("type"), "SD\n").unwrap();
        let found = sd_cards_in(&root.join("block")).unwrap();
        assert_eq!(found, [Drive { disk: "mmcblk1".into(), parts: vec![("mmcblk1p1".into(), 124_727_296 * 512)] }], "the phone's eMMC and its boot area are left out");
        assert!(drives_in(&root.join("block")).unwrap().is_empty(), "an SD card is no USB drive");
        let hosts = root.join("mmc_host");
        fs::create_dir_all(&hosts).unwrap();
        symlink(root.join("devices/platform/soc/c0c4000.sdhci/mmc_host/mmc0"), hosts.join("mmc0")).unwrap();
        assert!(!sd_slot_in(&hosts).unwrap(), "the eMMC's controller is no slot");
        fs::create_dir_all(root.join("devices/platform/soc/c084000.sdhci/mmc_host/mmc2")).unwrap();
        symlink(root.join("devices/platform/soc/c084000.sdhci/mmc_host/mmc2"), hosts.join("mmc2")).unwrap();
        assert!(sd_slot_in(&hosts).unwrap(), "an empty slot is a slot");
        assert!(!sd_slot_in(&root.join("none")).unwrap());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_largest_partition_is_tried_first_and_a_disk_without_any_whole() {
        let mac = Drive { disk: "sdg".into(), parts: vec![("sdg1".into(), 209_715_200), ("sdg2".into(), 63_000_000_000)] };
        assert_eq!(mac.candidates(), ["sdg2", "sdg1"], "the data before the EFI partition in front of it");
        let floppy = Drive { disk: "sdh".into(), parts: Vec::new() };
        assert_eq!(floppy.candidates(), ["sdh"]);
    }
}
