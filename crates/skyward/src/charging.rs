//! Fast charging, turned off by holding the battery's charge current down.
//! The charger driver's own limit is the most it charges at; a phone whose
//! battery lets it be written charges at no more than [`SLOW`] with fast
//! charging off.

use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// Where the kernel lists what supplies power and what takes it.
const POWER_SUPPLIES: &str = "/sys/class/power_supply";

/// The most a battery charges at with fast charging off, in µA: what a
/// charger without fast charging gives.
const SLOW: u64 = 1_000_000;

/// Where the charge current the driver started with is kept while the
/// recovery runs, for a recovery started again after it has held it down.
const KEPT: &str = "/skyward/run/charge_current_max";

/// The battery's limit on its charge current.
pub struct Charging {
    limit: PathBuf,
    /// The limit the charger driver started with, in µA.
    full: u64,
}

impl Charging {
    /// The battery's limit, where the phone has a battery that lets it be
    /// written; none otherwise.
    pub fn find() -> Result<Option<Charging>> {
        let Ok(supplies) = fs::read_dir(POWER_SUPPLIES) else { return Ok(None) };
        for supply in supplies {
            let dir = supply?.path();
            if fs::read_to_string(dir.join("type")).is_ok_and(|t| t.trim() == "Battery") {
                let limit = dir.join("constant_charge_current_max");
                if writable(&limit) {
                    let full = match read(Path::new(KEPT)) {
                        Ok(full) => full,
                        Err(_) => {
                            let full = read(&limit)?;
                            fs::write(KEPT, full.to_string()).with_context(|| format!("keep {KEPT}"))?;
                            full
                        }
                    };
                    return Ok(Some(Charging { limit, full }));
                }
            }
        }
        Ok(None)
    }

    /// Charge as fast as the charger driver does, or at no more than
    /// [`SLOW`].
    pub fn set(&self, fast: bool) -> Result<()> {
        let to = if fast { self.full } else { self.full.min(SLOW) };
        fs::write(&self.limit, to.to_string()).with_context(|| format!("write {to} to {}", self.limit.display()))?;
        skyward_sys::kmsg(&format!("the battery charges at up to {} mA", to / 1000))
    }
}

/// A number the kernel shows in a file.
fn read(path: &Path) -> Result<u64> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    text.trim().parse().with_context(|| format!("{} says {text:?}", path.display()))
}

/// Whether the owner may write `path`, as root may.
fn writable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o200 != 0)
}
