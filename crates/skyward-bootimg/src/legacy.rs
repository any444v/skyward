use abootimg_oxide::{binrw::io::Cursor, Header, HeaderV0, HeaderV0Versioned};
use anyhow::{anyhow, bail, Context, Result};
use std::fs;
use std::path::Path;

/// A boot image with header version 0, 1 or 2, as phones that came out
/// before Android 11 carry: the kernel, often with its device tree appended
/// to it, the ramdisk and the sections after them, each padded to the
/// header's page size.
pub struct LegacyImage {
    pub header: HeaderV0,
    pub kernel: Vec<u8>,
    pub ramdisk: Vec<u8>,
    pub second: Vec<u8>,
    /// The recovery's own device tree overlay, of version 1 and 2.
    pub recovery_dtbo: Vec<u8>,
    /// The device tree, of version 2.
    pub dtb: Vec<u8>,
}

fn section(bytes: &[u8], at: usize, len: u32, what: &str) -> Result<Vec<u8>> {
    let end = at + len as usize;
    bytes.get(at..end).map(<[u8]>::to_vec).ok_or_else(|| anyhow!("{what} runs past the end of the image"))
}

impl LegacyImage {
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
        LegacyImage::parse(&bytes).with_context(|| format!("read {}", path.display()))
    }

    /// The image `bytes` hold, as a partition holds it: the image, then
    /// whatever fills the partition after it.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let header = match Header::parse(&mut Cursor::new(bytes)).context("header")? {
            Header::V0(h) => h,
            Header::V3(h) => bail!("header version {} has no legacy layout", h.header_version()),
        };
        let kernel = section(bytes, header.kernel_position(), header.kernel_size, "kernel")?;
        let ramdisk = section(bytes, header.ramdisk_position(), header.ramdisk_size, "ramdisk")?;
        let second = section(bytes, header.second_bootloader_position(), header.second_bootloader_size, "second stage")?;
        let (dtbo_size, dtb_size) = match header.versioned {
            HeaderV0Versioned::V0 => (0, 0),
            HeaderV0Versioned::V1 { recovery_dtbo_size, .. } => (recovery_dtbo_size, 0),
            HeaderV0Versioned::V2 { recovery_dtbo_size, dtb_size, .. } => (recovery_dtbo_size, dtb_size),
        };
        let recovery_dtbo = section(bytes, header.recovery_dtbo_position(), dtbo_size, "recovery dtbo")?;
        let dtb = match header.dtb_position() {
            Some(at) => section(bytes, at, dtb_size, "dtb")?,
            None => Vec::new(),
        };
        Ok(LegacyImage { header, kernel, ramdisk, second, recovery_dtbo, dtb })
    }

    /// Add `args` to the end of the kernel's command line. The header holds
    /// it in two fields, which the bootloader joins, so it may run on from
    /// the first into the second; it ends in a zero byte.
    pub fn append_cmdline(&mut self, args: &[String]) -> Result<()> {
        let cmdline = &mut self.header.cmdline;
        let mut text: Vec<u8> = cmdline.iter().copied().take_while(|b| *b != 0).collect();
        for arg in args {
            if arg.is_empty() || arg.bytes().any(|b| b == 0 || b.is_ascii_whitespace()) {
                bail!("{arg:?} is not one argument of a kernel command line");
            }
            if !text.is_empty() {
                text.push(b' ');
            }
            text.extend_from_slice(arg.as_bytes());
        }
        if text.len() >= cmdline.len() {
            bail!("a command line of {} bytes does not fit the header's {}", text.len(), cmdline.len() - 1);
        }
        cmdline.fill(0);
        cmdline[..text.len()].copy_from_slice(&text);
        Ok(())
    }

    /// The image with sizes taken from its parts. Its hash digest, which
    /// only a locked bootloader of some makers reads, is left empty.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let size = |part: &[u8], what: &str| u32::try_from(part.len()).with_context(|| format!("{what} size"));
        let mut header = self.header.clone();
        header.kernel_size = size(&self.kernel, "kernel")?;
        header.ramdisk_size = size(&self.ramdisk, "ramdisk")?;
        header.second_bootloader_size = size(&self.second, "second stage")?;
        let dtbo_size = size(&self.recovery_dtbo, "recovery dtbo")?;
        let dtb_len = size(&self.dtb, "dtb")?;
        match &mut header.versioned {
            HeaderV0Versioned::V0 => {
                if dtbo_size != 0 || dtb_len != 0 {
                    bail!("a version 0 header has no place for a recovery dtbo or a dtb");
                }
            }
            HeaderV0Versioned::V1 { recovery_dtbo_size, .. } => {
                if dtb_len != 0 {
                    bail!("a version 1 header has no place for a dtb");
                }
                *recovery_dtbo_size = dtbo_size;
            }
            HeaderV0Versioned::V2 { recovery_dtbo_size, dtb_size, .. } => {
                *recovery_dtbo_size = dtbo_size;
                *dtb_size = dtb_len;
            }
        }
        header.hash_digest = [0; 32];
        let page = header.page_size as usize;
        if page == 0 || !page.is_power_of_two() {
            bail!("page size {page} is not a power of two");
        }
        let mut out = Vec::new();
        Header::V0(header).write(&mut out).context("write header")?;
        let pad = |out: &mut Vec<u8>| out.resize(out.len().div_ceil(page) * page, 0);
        pad(&mut out);
        for part in [&self.kernel, &self.ramdisk, &self.second, &self.recovery_dtbo, &self.dtb] {
            out.extend_from_slice(part);
            pad(&mut out);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(version: HeaderV0Versioned) -> LegacyImage {
        let mut cmdline = Box::new([0u8; 1536]);
        cmdline[..12].copy_from_slice(b"console=null");
        let header = HeaderV0 {
            kernel_size: 0,
            kernel_addr: 0x8000,
            ramdisk_size: 0,
            ramdisk_addr: 0x0100_0000,
            second_bootloader_size: 0,
            second_bootloader_addr: 0,
            tags_addr: 0x100,
            page_size: 4096,
            osversionpatch: abootimg_oxide::OsVersionPatch(0),
            board_name: [0; 16],
            hash_digest: [7; 32],
            cmdline,
            versioned: version,
        };
        LegacyImage { header, kernel: vec![1; 5000], ramdisk: vec![2; 300], second: Vec::new(), recovery_dtbo: Vec::new(), dtb: Vec::new() }
    }

    #[test]
    fn arguments_go_after_the_command_line_and_may_run_into_its_second_field() {
        let mut img = image(HeaderV0Versioned::V0);
        img.append_cmdline(&["androidboot.selinux=permissive".into()]).unwrap();
        let back = LegacyImage::parse(&img.to_bytes().unwrap()).unwrap();
        assert!(back.header.cmdline.starts_with(b"console=null androidboot.selinux=permissive\0"));
        let long = "x".repeat(600);
        img.append_cmdline(std::slice::from_ref(&long)).unwrap();
        let back = LegacyImage::parse(&img.to_bytes().unwrap()).unwrap();
        let text: Vec<u8> = back.header.cmdline.iter().copied().take_while(|b| *b != 0).collect();
        assert!(text.ends_with(long.as_bytes()) && text.len() > 512, "the second field carries the rest");
        assert!(img.append_cmdline(&["y".repeat(1000)]).is_err(), "what does not fit is refused");
        assert!(img.append_cmdline(&["a b".into()]).is_err());
    }

    #[test]
    fn a_version_0_image_reads_back_as_written() {
        let img = image(HeaderV0Versioned::V0);
        let bytes = img.to_bytes().unwrap();
        assert_eq!(bytes.len(), 4096 * 4, "header, two pages of kernel and one of ramdisk");
        let back = LegacyImage::parse(&bytes).unwrap();
        assert_eq!((back.kernel, back.ramdisk), (img.kernel, img.ramdisk));
        assert_eq!(back.header.cmdline, img.header.cmdline, "the command line is kept");
        assert_eq!(back.header.hash_digest, [0; 32], "the digest is not kept, as the parts changed");
        assert_eq!(back.header.header_version(), 0);
    }

    #[test]
    fn a_version_2_image_keeps_its_dtb() {
        let mut img = image(HeaderV0Versioned::V2 { recovery_dtbo_size: 0, recovery_dtbo_addr: 0, dtb_size: 0, dtb_addr: 0x0110_0000 });
        img.recovery_dtbo = vec![3; 10];
        img.dtb = vec![4; 20];
        let back = LegacyImage::parse(&img.to_bytes().unwrap()).unwrap();
        assert_eq!((back.recovery_dtbo, back.dtb), (img.recovery_dtbo, img.dtb));
    }

    #[test]
    fn a_version_0_image_takes_no_dtb() {
        let mut img = image(HeaderV0Versioned::V0);
        img.dtb = vec![4; 20];
        assert!(img.to_bytes().is_err());
    }
}
