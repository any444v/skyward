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

/// The battery's switches that stop its charging with the charger still
/// plugged in, by the names kernels give them.
const STOP_SWITCHES: [&str; 2] = ["charging_enabled", "battery_charging_enabled"];

/// How far below the level chosen the battery charges again, once it
/// stopped there: what the pages tell, as `CHARGE_RESUME`.
pub const RESUME_BELOW: u8 = 5;

/// The battery's switch that stops its charging, so that it stays short of
/// full on a charger left plugged in.
pub struct Stop {
    switch: PathBuf,
    held: bool,
    /// Where the supplies besides the battery say whether a cable is in:
    /// some drivers take a charger offline once charging stops, though
    /// its cable stays in.
    present: Vec<PathBuf>,
}

impl Stop {
    /// The switch, where the phone's battery has one the recovery may
    /// write; charging goes on, whatever an earlier start left.
    pub fn find() -> Option<Stop> {
        let switch = switches().into_iter().next()?;
        let present = fs::read_dir(POWER_SUPPLIES)
            .map(|supplies| {
                supplies
                    .flatten()
                    .map(|s| s.path())
                    .filter(|dir| fs::read_to_string(dir.join("type")).is_ok_and(|t| t.trim() != "Battery"))
                    .map(|dir| dir.join("present"))
                    .filter(|p| p.exists())
                    .collect()
            })
            .unwrap_or_default();
        let mut stop = Stop { switch, held: true, present };
        if let Err(e) = stop.hold(false) {
            let _ = skyward_sys::kmsg(&format!("charging could not be let go on: {e:#}"));
        }
        Some(stop)
    }

    /// Whether charging is stopped.
    pub fn held(&self) -> bool {
        self.held
    }

    /// Whether a charger's cable is still in, as far as the supplies say
    /// with charging stopped.
    pub fn cable_in(&self) -> bool {
        self.present.iter().any(|p| fs::read_to_string(p).is_ok_and(|v| v.trim() == "1"))
    }

    /// Stop charging, or let it go on.
    pub fn hold(&mut self, held: bool) -> Result<()> {
        if held == self.held {
            return Ok(());
        }
        let to = if held { "0" } else { "1" };
        fs::write(&self.switch, to).with_context(|| format!("write {to} to {}", self.switch.display()))?;
        self.held = held;
        skyward_sys::kmsg(if held { "charging stops at the level chosen" } else { "charging goes on" })
    }

    /// Whether the battery, at `level` and plugged in or not, is to stop
    /// charging with `stop_at` chosen, having stopped or not before.
    pub fn wanted(&self, level: u8, plugged: bool, stop_at: Option<u8>) -> bool {
        match stop_at {
            Some(at) if plugged => level >= at || (self.held && level + RESUME_BELOW > at),
            _ => false,
        }
    }
}

/// Let every battery charge again, as the recovery leaves for another
/// system that may not know to.
pub fn release() {
    for switch in switches() {
        if fs::read_to_string(&switch).is_ok_and(|v| v.trim() == "0") {
            let _ = fs::write(&switch, "1");
        }
    }
}

/// The batteries' switches that stop their charging, that root may write.
fn switches() -> Vec<PathBuf> {
    let Ok(supplies) = fs::read_dir(POWER_SUPPLIES) else { return Vec::new() };
    let mut out = Vec::new();
    for dir in supplies.flatten().map(|s| s.path()) {
        if fs::read_to_string(dir.join("type")).is_ok_and(|t| t.trim() == "Battery") {
            out.extend(STOP_SWITCHES.iter().map(|name| dir.join(name)).filter(|p| writable(p)).take(1));
        }
    }
    out
}

/// The flashlight's LED, by the names kernels give it.
const TORCHES: [&str; 4] = ["flashlight", "torch-light0", "led:torch_0", "led:flash_torch"];

/// The flashlight: its LED's brightness and how bright it goes.
pub struct Torch {
    brightness: PathBuf,
    max: u64,
    /// What was last written to it.
    lit: u64,
}

impl Torch {
    /// The flashlight, where the phone has one; it starts out dark.
    pub fn find() -> Option<Torch> {
        let leds = Path::new("/sys/class/leds");
        let dir = TORCHES.iter().map(|name| leds.join(name)).find(|d| writable(&d.join("brightness")))?;
        let max = read(&dir.join("max_brightness")).unwrap_or(255).max(1);
        let mut torch = Torch { brightness: dir.join("brightness"), max, lit: u64::MAX };
        let _ = torch.light(None);
        Some(torch)
    }

    /// Light the flashlight at `level` of its full strength, or put it
    /// out; on Qualcomm's flash driver the steps are its current in mA.
    pub fn light(&mut self, level: Option<f32>) -> Result<()> {
        let to = level.map_or(0, |level| ((level.clamp(0.0, 1.0) * self.max as f32).round() as u64).clamp(1, self.max));
        if to == self.lit {
            return Ok(());
        }
        fs::write(&self.brightness, to.to_string()).with_context(|| format!("write {to} to {}", self.brightness.display()))?;
        self.lit = to;
        Ok(())
    }
}

/// The notification light: its red, green and blue LEDs.
pub struct Led {
    colours: [PathBuf; 3],
}

impl Led {
    /// The light, where the phone has all three of its LEDs; it starts out
    /// dark.
    pub fn find() -> Option<Led> {
        let leds = Path::new("/sys/class/leds");
        let colours = ["red", "green", "blue"].map(|name| leds.join(name).join("brightness"));
        if !colours.iter().all(|p| writable(p)) {
            return None;
        }
        let led = Led { colours };
        let _ = led.set(0);
        Some(led)
    }

    /// Light it red, green or blue, by number from 1, or put it out with 0.
    pub fn set(&self, colour: u8) -> Result<()> {
        for (k, path) in self.colours.iter().enumerate() {
            let to = if usize::from(colour) == k + 1 { "255" } else { "0" };
            fs::write(path, to).with_context(|| format!("write {to} to {}", path.display()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charging_stops_at_the_level_and_goes_on_a_few_below() {
        let mut stop = Stop { switch: PathBuf::from("/nonexistent"), held: false, present: Vec::new() };
        assert!(!stop.wanted(79, true, Some(80)));
        assert!(stop.wanted(80, true, Some(80)));
        assert!(!stop.wanted(95, false, Some(80)), "unplugged, there is nothing to stop");
        assert!(!stop.wanted(95, true, None));
        stop.held = true;
        assert!(stop.wanted(78, true, Some(80)), "held, it waits to fall further");
        assert!(!stop.wanted(80 - RESUME_BELOW, true, Some(80)));
    }
}
