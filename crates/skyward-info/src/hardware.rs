//! What the phone is made of beyond its specs sheet: the storage chip and
//! how worn it is, the panel, the processor's clusters and how warm it
//! runs, and the board the factory names.

use super::{parse, read_opt, SYS_BLOCK};
use anyhow::{anyhow, Context, Result};
use skyward_sys::prop;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const THERMAL: &str = "/sys/class/thermal";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hardware {
    /// The chip internal storage lives on.
    pub chip: Option<Chip>,
    /// The panel the bootloader names, as `(maker, controller)` where they
    /// are told apart, such as `("BOE", "FT8719")`, or its name whole.
    pub panel: Option<Panel>,
    /// The processor's clusters, slowest first: how many cores each has,
    /// and the most each runs at in kHz.
    pub clusters: Vec<(u32, u32)>,
    /// The warmest of the processor's sensors, and the graphics', in
    /// tenths of a degree Celsius.
    pub cpu_temp: Option<i32>,
    pub gpu_temp: Option<i32>,
    /// What the factory calls the board: its revision, such as `4.20.0`,
    /// and the market it was made for, such as `Global`.
    pub revision: Option<String>,
    pub region: Option<String>,
    pub serial: Option<String>,
    /// How long the phone has run since it started, in seconds.
    pub uptime: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Panel {
    Known { maker: String, controller: String },
    Named(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipKind {
    Emmc,
    Ufs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chip {
    pub kind: ChipKind,
    /// Its maker, by name where the maker's number is known.
    pub maker: String,
    pub model: String,
    /// The month it was made in, as `(year, month)`.
    pub made: Option<(u16, u8)>,
    /// How much of its life it has used, by the tenth: 1 for 0–10%, up to
    /// 10 for 90–100% and 11 for past its life. The worse of its two kinds
    /// of cell, where it tells both.
    pub wear: Option<u8>,
    /// How much of the blocks it keeps in reserve it has used: 1 normal,
    /// 2 past 80%, 3 past 90%.
    pub reserve: Option<u8>,
}

/// The phone's hardware, as far as it tells; a reading it does not have is
/// left out.
pub fn read(disk: Option<&Path>) -> Result<Hardware> {
    Ok(Hardware {
        chip: disk.map(chip).transpose()?.flatten(),
        panel: fs::read_to_string("/proc/cmdline").ok().and_then(|line| panel(&line)),
        clusters: clusters(Path::new(super::CPU))?,
        cpu_temp: warmest(Path::new(THERMAL), &["cpu"])?,
        gpu_temp: warmest(Path::new(THERMAL), &["gpu"])?,
        revision: prop("ro.boot.hwversion").filter(|v| !v.is_empty()),
        region: prop("ro.boot.hwc").filter(|v| !v.is_empty()),
        serial: prop("ro.serialno").filter(|v| !v.is_empty()),
        uptime: fs::read_to_string("/proc/uptime").ok().and_then(|s| uptime(&s)),
    })
}

/// The disk the userdata partition lies on, in sysfs.
pub fn userdata_disk() -> Result<PathBuf> {
    let link = Path::new(skyward_block::BY_NAME).join("userdata");
    let dev = fs::canonicalize(&link).with_context(|| format!("resolve {}", link.display()))?;
    let name = dev.file_name().ok_or_else(|| anyhow!("{} has no device name", dev.display()))?;
    let part = fs::canonicalize(Path::new(SYS_BLOCK).join(name)).with_context(|| format!("resolve {}", dev.display()))?;
    // A partition's folder is in its disk's.
    Ok(if part.join("partition").exists() { part.parent().ok_or_else(|| anyhow!("{} has no disk", part.display()))?.to_path_buf() } else { part })
}

fn chip(disk: &Path) -> Result<Option<Chip>> {
    let dev = disk.join("device");
    if read_opt(dev.join("type"))?.as_deref() == Some("MMC") {
        let Some(model) = read_opt(dev.join("name"))? else { return Ok(None) };
        let maker = read_opt(dev.join("manfid"))?.and_then(|id| u32::from_str_radix(id.trim_start_matches("0x"), 16).ok());
        return Ok(Some(Chip {
            kind: ChipKind::Emmc,
            maker: maker.map(|id| emmc_maker(id).map_or_else(|| format!("0x{id:02x}"), str::to_string)).unwrap_or_default(),
            model,
            made: read_opt(dev.join("date"))?.and_then(|d| made(&d)),
            wear: read_opt(dev.join("life_time"))?.and_then(|l| life(&l)),
            reserve: read_opt(dev.join("pre_eol_info"))?.and_then(|p| hex(&p)).filter(|p| (1..=3).contains(p)),
        }));
    }
    // A SCSI disk, as UFS is: its vendor and model as its inquiry says.
    match (read_opt(dev.join("vendor"))?, read_opt(dev.join("model"))?) {
        (Some(maker), Some(model)) => Ok(Some(Chip { kind: ChipKind::Ufs, maker, model, made: None, wear: None, reserve: None })),
        _ => Ok(None),
    }
}

/// The makers of eMMC chips by the number JEDEC gives them.
fn emmc_maker(id: u32) -> Option<&'static str> {
    Some(match id {
        0x02 | 0x45 => "SanDisk",
        0x11 => "Kioxia",
        0x13 | 0xfe => "Micron",
        0x15 => "Samsung",
        0x70 => "Kingston",
        0x88 => "Foresee",
        0x90 => "SK hynix",
        0x9b => "YMTC",
        0xd6 => "Longsys",
        0xf4 => "Biwin",
        _ => return None,
    })
}

/// `10/2018` as the kernel writes an eMMC's date.
fn made(date: &str) -> Option<(u16, u8)> {
    let (m, y) = date.split_once('/')?;
    let (month, year): (u8, u16) = (m.parse().ok()?, y.parse().ok()?);
    (1..=12).contains(&month).then_some((year, month))
}

fn hex(s: &str) -> Option<u8> {
    u8::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
}

/// `0x01 0x02`: the life used of each kind of cell; the worse counts.
fn life(s: &str) -> Option<u8> {
    s.split_whitespace().filter_map(hex).filter(|v| (1..=11).contains(v)).max()
}

/// The panel in the bootloader's line to the kernel: Qualcomm's display
/// drivers name it `qcom,mdss_dsi_<controller>_<…>_<maker>_<…>`.
fn panel(cmdline: &str) -> Option<Panel> {
    let at = cmdline.find("mdss_dsi_")? + "mdss_dsi_".len();
    let name: String = cmdline[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let name = name.trim_end_matches("_display").trim_end_matches("_video").trim_end_matches("_cmd");
    if name.is_empty() {
        return None;
    }
    const MAKERS: [(&str, &str); 14] = [
        ("boe", "BOE"),
        ("tianma", "Tianma"),
        ("csot", "CSOT"),
        ("shenchao", "Shenchao"),
        ("ebbg", "EBBG"),
        ("auo", "AUO"),
        ("lgd", "LG Display"),
        ("samsung", "Samsung"),
        ("jdi", "JDI"),
        ("sharp", "Sharp"),
        ("truly", "Truly"),
        ("visionox", "Visionox"),
        ("innolux", "Innolux"),
        ("hlt", "HLT"),
    ];
    let words: Vec<&str> = name.split('_').collect();
    let maker = words.iter().find_map(|w| MAKERS.iter().find(|(k, _)| k == w).map(|(_, v)| *v));
    // The controller is the first word that has digits in it.
    let controller = words.iter().find(|w| w.chars().any(|c| c.is_ascii_digit()) && w.chars().any(|c| c.is_ascii_alphabetic()));
    Some(match (maker, controller) {
        (Some(maker), Some(controller)) => Panel::Known { maker: maker.into(), controller: controller.to_ascii_uppercase() },
        _ => Panel::Named(name.to_string()),
    })
}

/// The cores by the most each runs at, slowest first, with how many run
/// at each.
fn clusters(root: &Path) -> Result<Vec<(u32, u32)>> {
    let ids = super::cpulist(&super::read(root.join("possible"))?)?;
    let mut by: BTreeMap<u32, u32> = BTreeMap::new();
    for id in ids {
        if let Some(khz) = super::parse_opt::<u32>(root.join(format!("cpu{id}/cpufreq/cpuinfo_max_freq")), "cpuinfo_max_freq")? {
            *by.entry(khz).or_default() += 1;
        }
    }
    Ok(by.into_iter().map(|(khz, n)| (n, khz)).collect())
}

/// The warmest of the thermal zones whose type begins with one of
/// `prefixes`, in tenths of a degree; a zone that reads in whole degrees
/// rather than thousandths is taken as it says.
fn warmest(root: &Path, prefixes: &[&str]) -> Result<Option<i32>> {
    let Ok(zones) = fs::read_dir(root) else { return Ok(None) };
    let mut warmest = None;
    for zone in zones {
        let dir = zone?.path();
        let Some(kind) = read_opt(dir.join("type")).ok().flatten() else { continue };
        if !prefixes.iter().any(|p| kind.starts_with(p)) {
            continue;
        }
        // A sensor not powered answers with an error; it is passed over.
        let Some(t) = fs::read_to_string(dir.join("temp")).ok().and_then(|t| parse::<i32>(t.trim(), "temp").ok()) else { continue };
        let tenths = if t.abs() >= 1000 { t / 100 } else { t * 10 };
        warmest = Some(warmest.map_or(tenths, |w: i32| w.max(tenths)));
    }
    Ok(warmest)
}

fn uptime(s: &str) -> Option<u64> {
    s.split_whitespace().next()?.parse::<f64>().ok().map(|v| v as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_is_told_by_its_maker_and_controller() {
        let line = "console=null mdss_mdp.panel=1:dsi:0:qcom,mdss_dsi_ft8719_e7t_boe_fhdplus_video:config0:1:none:cfg:single_dsi rootwait";
        assert_eq!(panel(line), Some(Panel::Known { maker: "BOE".into(), controller: "FT8719".into() }));
        let drm = "msm_drm.dsi_display0=qcom,mdss_dsi_k6_38_0c_0a_fhdp_dsc_cmd:";
        assert_eq!(panel(drm), Some(Panel::Named("k6_38_0c_0a_fhdp_dsc".into())));
        assert_eq!(panel("console=null"), None);
    }

    #[test]
    fn an_emmc_tells_when_it_was_made_and_how_worn_it_is() {
        assert_eq!(made("10/2018"), Some((2018, 10)));
        assert_eq!(made("13/2018"), None);
        assert_eq!(life("0x01 0x03"), Some(3));
        assert_eq!(life("0x00 0x00"), None, "a chip that does not say");
        assert_eq!(emmc_maker(0x15), Some("Samsung"));
    }

    #[test]
    fn the_cores_are_grouped_by_how_fast_they_run() {
        let root = std::env::temp_dir().join(format!("skyward-clusters-{}", std::process::id()));
        for (id, khz) in [(0, 1_612_800), (1, 1_612_800), (2, 1_804_800)] {
            let dir = root.join(format!("cpu{id}/cpufreq"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("cpuinfo_max_freq"), format!("{khz}\n")).unwrap();
        }
        fs::write(root.join("possible"), "0-2\n").unwrap();
        assert_eq!(clusters(&root).unwrap(), vec![(2, 1_612_800), (1, 1_804_800)]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_warmest_sensor_of_a_kind_counts() {
        let root = std::env::temp_dir().join(format!("skyward-thermal-{}", std::process::id()));
        for (k, (kind, temp)) in [("cpu-1-0-usr", "39400"), ("cpuss-0-usr", "41250"), ("gpu-usr", "40100"), ("battery", "35800"), ("cpu-old", "38")].iter().enumerate() {
            let dir = root.join(format!("thermal_zone{k}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("type"), kind).unwrap();
            fs::write(dir.join("temp"), temp).unwrap();
        }
        assert_eq!(warmest(&root, &["cpu"]).unwrap(), Some(412));
        assert_eq!(warmest(&root, &["gpu"]).unwrap(), Some(401));
        assert_eq!(warmest(&root, &["npu"]).unwrap(), None);
        fs::remove_dir_all(&root).unwrap();
    }
}
