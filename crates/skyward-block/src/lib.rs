use anyhow::{Context, Result};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub mod area;
pub mod dm;
pub mod erase;
pub mod fsck;
pub mod fstab;
pub mod loopdev;
pub mod mount;
pub mod probe;
pub mod tools;
pub mod usb;

pub const BY_NAME: &str = "/dev/block/by-name";

/// A bootloader parameter such as `androidboot.slot_suffix`, from bootconfig
/// or, on kernels without it, the command line. Root tools can rewrite the
/// matching `ro.boot.*` properties; these files come from the kernel.
pub fn boot_param(key: &str) -> Result<Option<String>> {
    for src in ["/proc/bootconfig", "/proc/cmdline"] {
        match fs::read_to_string(src) {
            Ok(s) => {
                if let Some(v) = find_kv(&s, key) {
                    return Ok(Some(v));
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("read {src}")),
        }
    }
    Ok(None)
}

/// Active slot suffix (`_a` / `_b`), or `None` on devices that are not A/B.
pub fn slot_suffix() -> Result<Option<String>> {
    boot_param("androidboot.slot_suffix")
}

/// The partition super's metadata is on. A phone that came out with super
/// has a partition of that name; one that got dynamic partitions later
/// keeps them in the partitions it had, and its bootloader names the one
/// holding the metadata, as `androidboot.super_partition=system` on the
/// Redmi Note 6 Pro, of the booted slot where it has slots.
pub fn super_partition() -> Result<PathBuf> {
    let Some(name) = boot_param("androidboot.super_partition")? else { return Ok(Path::new(BY_NAME).join("super")) };
    let suffix = slot_suffix()?.unwrap_or_default();
    Ok(Path::new(BY_NAME).join(format!("{name}{suffix}")))
}

/// The recovery's own tables of the phone's filesystems, which the recovery
/// reads before any of the phone's partitions is mounted.
const RECOVERY_FSTABS: [&str; 2] = ["/system/etc/recovery.fstab", "/etc/recovery.fstab"];

/// The partition /metadata is on: the one the recovery's own table names,
/// as the Redmi Note 6 Pro keeps it on logdump, or the one named metadata.
pub fn metadata_partition() -> PathBuf {
    let by_name = Path::new(BY_NAME).join("metadata");
    if by_name.exists() {
        return by_name;
    }
    for file in RECOVERY_FSTABS {
        let Ok(text) = fs::read_to_string(file) else { continue };
        if let Some(device) = fstab::entries(&text).iter().filter(|e| e.mount_point == "/metadata").find_map(|e| fstab::device(e).ok()) {
            return PathBuf::from(device);
        }
    }
    by_name
}

fn find_kv(haystack: &str, key: &str) -> Option<String> {
    // Kernel cmdline form: whitespace-separated `key=value` tokens. The
    // bootloader appends what it says after the image's own command line,
    // so the last of a key's values is the one that holds: the Redmi Note 6
    // Pro's image says `androidboot.verifiedbootstate=green` whatever the
    // bootloader, unlocked, says after it.
    let mut said = haystack.split_whitespace().filter_map(|tok| {
        let val = tok.strip_prefix(key)?.strip_prefix('=')?.trim_matches('"').trim_end_matches(',');
        (!val.is_empty()).then(|| val.to_string())
    });
    if let Some(val) = said.next_back() {
        return Some(val);
    }
    // bootconfig form: one `key = "value"` per line.
    for line in haystack.lines() {
        if let Some((k, v)) = line.split_once('=')
            && k.trim() == key
        {
            let val = v.trim().trim_matches('"').trim_end_matches(',').trim_matches('"');
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct Partition {
    pub name: String,
    pub path: PathBuf,
}

/// Enumerate the `by-name` partition links, resolving each to its block device.
pub fn list_by_name(dir: impl AsRef<Path>) -> Result<Vec<Partition>> {
    let dir = dir.as_ref();
    let mut out = Vec::new();
    for ent in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let ent = ent?;
        let name = ent.file_name().to_string_lossy().into_owned();
        let path = fs::canonicalize(ent.path()).unwrap_or_else(|_| ent.path());
        out.push(Partition { name, path });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

#[cfg(target_os = "android")]
pub fn size_bytes(path: impl AsRef<Path>) -> Result<u64> {
    use std::os::unix::io::AsRawFd;
    // _IOR(0x12, 114, size_t) on aarch64 Linux. bionic's ioctl request arg is
    // a c_int, so the request is reinterpreted into it rather than widened.
    const BLKGETSIZE64: u32 = 0x8008_1272;
    let f = fs::File::open(path.as_ref())
        .with_context(|| format!("open {}", path.as_ref().display()))?;
    let mut size: u64 = 0;
    let rc = unsafe {
        libc::ioctl(f.as_raw_fd(), BLKGETSIZE64 as libc::c_int, &mut size as *mut u64)
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error()).context("BLKGETSIZE64");
    }
    Ok(size)
}

#[cfg(not(target_os = "android"))]
pub fn size_bytes(_path: impl AsRef<Path>) -> Result<u64> {
    anyhow::bail!("size_bytes is only implemented on android")
}

/// A block device's (major, minor).
#[cfg(target_os = "android")]
pub fn devnum(path: impl AsRef<Path>) -> Result<(u32, u32)> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let p = path.as_ref();
    let meta = fs::metadata(p).with_context(|| format!("stat {}", p.display()))?;
    anyhow::ensure!(meta.file_type().is_block_device(), "{} is not a block device", p.display());
    let rdev = meta.rdev() as libc::dev_t;
    Ok((libc::major(rdev) as u32, libc::minor(rdev) as u32))
}

#[cfg(not(target_os = "android"))]
pub fn devnum(path: impl AsRef<Path>) -> Result<(u32, u32)> {
    anyhow::bail!("this host has no block device {}", path.as_ref().display())
}

/// Whether a block device is marked read-only, as Android marks one when
/// it mounts it read-only; writing to one so marked is refused whether or
/// not it is still mounted.
#[cfg(target_os = "android")]
pub fn read_only(path: impl AsRef<Path>) -> Result<bool> {
    use std::os::unix::io::AsRawFd;
    // _IO(0x12, 94)
    const BLKROGET: u32 = 0x125e;
    let p = path.as_ref();
    let f = fs::File::open(p).with_context(|| format!("open {}", p.display()))?;
    let mut marked: libc::c_int = 0;
    if unsafe { libc::ioctl(f.as_raw_fd(), BLKROGET as libc::c_int, &mut marked as *mut libc::c_int) } != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("ask whether {} is read-only", p.display()));
    }
    Ok(marked != 0)
}

#[cfg(not(target_os = "android"))]
pub fn read_only(path: impl AsRef<Path>) -> Result<bool> {
    anyhow::bail!("this host has no block device {}", path.as_ref().display())
}

/// Mark a block device read-only, or take the mark off it.
#[cfg(target_os = "android")]
pub fn set_read_only(path: impl AsRef<Path>, read_only: bool) -> Result<()> {
    use std::os::unix::io::AsRawFd;
    // _IO(0x12, 93)
    const BLKROSET: u32 = 0x125d;
    let p = path.as_ref();
    let f = fs::File::open(p).with_context(|| format!("open {}", p.display()))?;
    let mark = libc::c_int::from(read_only);
    if unsafe { libc::ioctl(f.as_raw_fd(), BLKROSET as libc::c_int, &mark as *const libc::c_int) } != 0 {
        let what = if read_only { "mark" } else { "no longer mark" };
        return Err(std::io::Error::last_os_error()).with_context(|| format!("{what} {} read-only", p.display()));
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
pub fn set_read_only(path: impl AsRef<Path>, _read_only: bool) -> Result<()> {
    anyhow::bail!("this host has no block device {}", path.as_ref().display())
}

/// Drop the device's cached pages, so reading it back reads the flash.
#[cfg(target_os = "android")]
pub fn drop_cache(f: &fs::File) -> Result<()> {
    use std::os::fd::AsRawFd;
    let rc = unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    if rc != 0 {
        return Err(std::io::Error::from_raw_os_error(rc).into());
    }
    Ok(())
}

/// Hosts run the tests on plain files, whose reads come from the same
/// cache either way.
#[cfg(not(target_os = "android"))]
pub fn drop_cache(_: &fs::File) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_slot_from_cmdline() {
        let line = "console=ttyMSM0 androidboot.slot_suffix=_b androidboot.hardware=qcom";
        assert_eq!(find_kv(line, "androidboot.slot_suffix").as_deref(), Some("_b"));
    }

    #[test]
    fn the_bootloader_s_word_after_the_image_s_holds() {
        let line = "cgroup_disable=pressure androidboot.verifiedbootstate=green androidboot.keymaster=1 androidboot.verifiedbootstate=orange";
        assert_eq!(find_kv(line, "androidboot.verifiedbootstate").as_deref(), Some("orange"));
    }

    #[test]
    fn parses_slot_from_bootconfig() {
        let line = "androidboot.slot_suffix = \"_a\"\nandroidboot.force_normal_boot = \"1\"";
        assert_eq!(find_kv(line, "androidboot.slot_suffix").as_deref(), Some("_a"));
    }

    #[cfg(target_os = "android")]
    #[test]
    fn on_the_phone_a_device_marked_read_only_takes_no_writing_until_the_mark_is_off() {
        use std::io::Write;
        let losetup = |args: &[&str]| {
            let out = std::process::Command::new("/system/bin/losetup").args(args).output().unwrap();
            assert!(out.status.success(), "losetup {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        let image = std::env::temp_dir().join(format!("skyward-read-only-{}.img", std::process::id()));
        fs::File::create(&image).unwrap().set_len(1 << 20).unwrap();
        let device = PathBuf::from(losetup(&["-f", "--show", image.to_str().unwrap()]));
        let write = || fs::OpenOptions::new().write(true).open(&device).and_then(|mut f| f.write_all(&[0x5a; 4096]));
        assert!(!read_only(&device).unwrap());
        write().unwrap();
        set_read_only(&device, true).unwrap();
        assert!(read_only(&device).unwrap());
        assert_eq!(write().unwrap_err().raw_os_error(), Some(libc::EPERM), "it opens, and is not written");
        set_read_only(&device, false).unwrap();
        assert!(!read_only(&device).unwrap());
        write().unwrap();
        losetup(&["-d", device.to_str().unwrap()]);
        fs::remove_file(&image).unwrap();
    }
}
