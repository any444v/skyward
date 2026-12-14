//! The networks the recovery has joined, kept from one start to the next so
//! that it joins them again by itself: each with its name, how it is
//! protected and its password, the one joined last first. They are kept as
//! JSON, a name in hex, since it need not be UTF-8, and a protection by its
//! name, so a later version that lists them otherwise reads them the same.

use crate::supplicant::{self, Security};
use crate::wlan::Network;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The longest name a network can have, in bytes.
pub const SSID_MAX: usize = 32;

/// How a network kept is protected, by name: those the recovery joins.
const SECURITIES: [(Security, &str); 5] =
    [(Security::Open, "open"), (Security::Owe, "owe"), (Security::Psk, "psk"), (Security::Sae, "sae"), (Security::PskSae, "psk_sae")];

/// A password, which what is printed of it leaves out: the recovery prints
/// each effect the pages ask for.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Secret({} characters)", self.0.chars().count())
    }
}

/// A network joined, and what it was joined with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// Its name as the access point sends it, which need not be UTF-8.
    pub ssid: Vec<u8>,
    pub security: Security,
    /// Empty for a network joined with none.
    pub password: Secret,
    /// No scan saw the network as it was joined: it hides its name, and
    /// answers only a scan that names it.
    pub hidden: bool,
    /// The network sees a MAC address of its own, made for it, rather than
    /// the phone's.
    pub random_mac: bool,
    /// Joined by itself when in range.
    pub auto_join: bool,
}

/// The MAC address a network joined with a random one sees: made from the
/// phone's own secret `key` and the network's name, so that it stays the
/// same for that network and tells nothing of the phone's or another's. It
/// is a locally administered one, for one interface.
pub fn network_mac(key: &[u8], ssid: &[u8]) -> [u8; 6] {
    let mut hash = Sha256::new();
    hash.update(b"skyward wlan mac\0");
    hash.update(key);
    hash.update(ssid);
    let digest = hash.finalize();
    let mut mac = [0u8; 6];
    mac.copy_from_slice(&digest[..6]);
    mac[0] = (mac[0] & 0xfc) | 0x02;
    mac
}

/// A MAC address as it is written, its bytes in hex between colons.
pub fn mac_text(mac: [u8; 6]) -> String {
    mac.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}

fn yes() -> bool {
    true
}

impl Saved {
    /// Its name to show: as UTF-8, with what is not put right.
    pub fn name(&self) -> String {
        String::from_utf8_lossy(&self.ssid).into_owned()
    }

    /// Whether a network of this name a scan found protected as `security`
    /// is this one: joined with a password as it was, or with none as it
    /// was, and with a password such a protection takes.
    pub fn fits(&self, security: Security) -> bool {
        security.password() == self.security.password() && supplicant::network_commands(0, &self.ssid, security, &self.password.0, self.hidden).is_ok()
    }
}

/// The networks kept, the one joined last first, each name once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedNetworks {
    networks: Vec<Saved>,
}

/// The networks as their file holds them.
#[derive(Serialize, Deserialize)]
struct File {
    #[serde(default)]
    networks: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    /// The name's bytes, in hex.
    ssid: String,
    /// The protection: open, owe, psk, sae or psk_sae.
    security: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    password: String,
    #[serde(default)]
    hidden: bool,
    /// Kept before this was, a network is joined with a random MAC address,
    /// as a new one is.
    #[serde(default = "yes")]
    random_mac: bool,
    #[serde(default = "yes")]
    auto_join: bool,
}

impl SavedNetworks {
    /// Read networks as [`SavedNetworks::text`] writes them. One whose name
    /// is no network's, or whose protection this version does not join, is
    /// left out, as is one named a second time.
    pub fn read(text: &str) -> Result<SavedNetworks> {
        let file: File = serde_json::from_str(text).context("read the networks kept")?;
        let mut networks: Vec<Saved> = Vec::new();
        for entry in file.networks {
            let Ok(ssid) = hex::decode(&entry.ssid) else { continue };
            let Some(&(security, _)) = SECURITIES.iter().find(|(_, name)| *name == entry.security) else { continue };
            if ssid.is_empty() || ssid.len() > SSID_MAX || networks.iter().any(|n| n.ssid == ssid) {
                continue;
            }
            networks.push(Saved {
                ssid,
                security,
                password: Secret(entry.password),
                hidden: entry.hidden,
                random_mac: entry.random_mac,
                auto_join: entry.auto_join,
            });
        }
        Ok(SavedNetworks { networks })
    }

    /// The networks as their file holds them.
    pub fn text(&self) -> String {
        let entry = |n: &Saved| Entry {
            ssid: hex::encode(&n.ssid),
            security: SECURITIES.iter().find(|(s, _)| *s == n.security).expect("a network kept is one the recovery joins").1.to_string(),
            password: n.password.0.clone(),
            hidden: n.hidden,
            random_mac: n.random_mac,
            auto_join: n.auto_join,
        };
        let file = File { networks: self.networks.iter().map(entry).collect() };
        serde_json::to_string_pretty(&file).expect("networks always make JSON") + "\n"
    }

    /// The networks, the one joined last first.
    pub fn all(&self) -> &[Saved] {
        &self.networks
    }

    /// The network kept under the name `ssid`.
    pub fn get(&self, ssid: &[u8]) -> Option<&Saved> {
        self.networks.iter().find(|n| n.ssid == ssid)
    }

    /// The network kept that `found`, one a scan found, is.
    pub fn of(&self, found: &Network) -> Option<&Saved> {
        self.get(&found.ssid).filter(|n| n.fits(found.security))
    }

    /// Keep `network`, just joined, ahead of the others, in place of what
    /// was kept under its name.
    pub fn remember(&mut self, network: Saved) {
        self.networks.retain(|n| n.ssid != network.ssid);
        self.networks.insert(0, network);
    }

    /// Have the network named `ssid` see a random MAC address, or the
    /// phone's.
    pub fn set_random_mac(&mut self, ssid: &[u8], on: bool) {
        if let Some(n) = self.networks.iter_mut().find(|n| n.ssid == ssid) {
            n.random_mac = on;
        }
    }

    /// Have the network named `ssid` joined by itself when in range, or
    /// only when chosen.
    pub fn set_auto_join(&mut self, ssid: &[u8], on: bool) {
        if let Some(n) = self.networks.iter_mut().find(|n| n.ssid == ssid) {
            n.auto_join = on;
        }
    }

    /// Keep the network named `ssid` no longer.
    pub fn forget(&mut self, ssid: &[u8]) {
        self.networks.retain(|n| n.ssid != ssid);
    }

    /// The network to join with no one asking, of those `found` in range:
    /// the one joined last of those kept, but for the ones `left` and those
    /// not to be joined by themselves.
    pub fn pick<'a>(&'a self, found: &'a [Network], left: &[Vec<u8>]) -> Option<(&'a Saved, &'a Network)> {
        self.networks.iter().filter(|n| n.auto_join && !left.contains(&n.ssid)).find_map(|n| found.iter().find(|f| f.ssid == n.ssid && n.fits(f.security)).map(|f| (n, f)))
    }

    /// The names of the networks kept that hide theirs, which a scan has
    /// to ask for by name to find.
    pub fn hidden(&self) -> Vec<Vec<u8>> {
        self.networks.iter().filter(|n| n.hidden).map(|n| n.ssid.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wlan::Bands;

    fn saved(name: &[u8], security: Security, password: &str) -> Saved {
        Saved { ssid: name.to_vec(), security, password: Secret(password.into()), hidden: false, random_mac: true, auto_join: true }
    }

    fn found(name: &[u8], security: Security) -> Network {
        Network { ssid: name.to_vec(), name: String::from_utf8_lossy(name).into_owned(), signal: -50, frequency: 5805, bands: Bands::of(5805), security }
    }

    fn kept(networks: &[Saved]) -> SavedNetworks {
        let mut all = SavedNetworks::default();
        for n in networks.iter().rev() {
            all.remember(n.clone());
        }
        all
    }

    #[test]
    fn the_networks_go_round_through_their_file() {
        let all = kept(&[
            saved("Skyward客厅".as_bytes(), Security::Psk, "pass\"word"),
            Saved { hidden: true, ..saved(b"\xff\xfe attic", Security::Sae, "密码") },
            saved(b"Skyward-Open", Security::Open, ""),
            saved(b"Skyward-Owe", Security::Owe, ""),
            saved(b"Skyward-Both", Security::PskSae, "12345678"),
            Saved { random_mac: false, auto_join: false, ..saved(b"Skyward-Mine", Security::Open, "") },
        ]);
        let back = SavedNetworks::read(&all.text()).unwrap();
        assert_eq!(back, all, "in the order they were kept, a name that is not UTF-8 as it is");
        assert_eq!(back.all()[1].name(), "\u{fffd}\u{fffd} attic");
        assert_eq!(SavedNetworks::read(&SavedNetworks::default().text()).unwrap(), SavedNetworks::default());
    }

    #[test]
    fn each_network_is_kept_as_what_it_means() {
        let all = kept(&[Saved { hidden: true, ..saved(b"Skyward", Security::Psk, "secret12") }, saved(b"Open", Security::Open, "")]);
        let json: serde_json::Value = serde_json::from_str(&all.text()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "networks": [
                { "ssid": "536b7977617264", "security": "psk", "password": "secret12", "hidden": true, "random_mac": true, "auto_join": true },
                { "ssid": "4f70656e", "security": "open", "hidden": false, "random_mac": true, "auto_join": true },
            ] })
        );
    }

    #[test]
    fn what_this_version_cannot_join_is_left_out() {
        let text = r#"{ "version": 2, "networks": [
            { "ssid": "536b7977617264", "security": "psk", "password": "secret12", "band": "5" },
            { "ssid": "not hex", "security": "psk", "password": "secret12" },
            { "ssid": "", "security": "open" },
            { "ssid": "4141414141414141414141414141414141414141414141414141414141414141aa", "security": "open" },
            { "ssid": "4f70656e", "security": "wpa4", "password": "secret12" },
            { "ssid": "536b7977617264", "security": "open" },
            { "ssid": "4f70656e", "security": "owe" }
        ] }"#;
        let all = SavedNetworks::read(text).unwrap();
        assert_eq!(all.all(), [saved(b"Skyward", Security::Psk, "secret12"), saved(b"Open", Security::Owe, "")]);
        assert_eq!(SavedNetworks::read("{}").unwrap(), SavedNetworks::default(), "a file with none");
        assert!(SavedNetworks::read("networks = []").is_err(), "not JSON");
        assert!(SavedNetworks::read(r#"{ "networks": [{ "ssid": "4f70656e" }] }"#).is_err(), "a network kept names its protection");
    }

    #[test]
    fn a_network_joined_again_goes_first_with_what_it_was_joined_with() {
        let mut all = kept(&[saved(b"Home", Security::Psk, "old-password"), saved(b"Office", Security::Psk, "12345678")]);
        all.remember(saved(b"Office", Security::Sae, "new"));
        assert_eq!(all.all(), [saved(b"Office", Security::Sae, "new"), saved(b"Home", Security::Psk, "old-password")]);
        assert_eq!(all.get(b"Home").map(|n| n.password.0.as_str()), Some("old-password"));
        all.forget(b"Office");
        assert_eq!(all.all(), [saved(b"Home", Security::Psk, "old-password")]);
        all.forget(b"Nowhere");
        assert_eq!(all.all().len(), 1);
    }

    #[test]
    fn a_network_found_is_the_one_kept_where_its_password_still_joins_it() {
        let home = saved(b"Home", Security::Psk, "12345678");
        assert!(home.fits(Security::Psk) && home.fits(Security::PskSae) && home.fits(Security::Sae), "a router moved on to WPA3");
        assert!(!home.fits(Security::Open) && !home.fits(Security::Owe), "one of its name that asks no password is another");
        assert!(!home.fits(Security::Wep) && !home.fits(Security::Enterprise));
        let short = saved(b"Home", Security::Sae, "short");
        assert!(short.fits(Security::Sae) && !short.fits(Security::Psk), "a password WPA2 cannot take");
        let open = saved(b"Cafe", Security::Open, "");
        assert!(open.fits(Security::Open) && open.fits(Security::Owe) && !open.fits(Security::Psk) && !open.fits(Security::Wep));
        let all = kept(&[home.clone(), open]);
        assert_eq!(all.of(&found(b"Home", Security::PskSae)), Some(&home));
        assert_eq!(all.of(&found(b"Home", Security::Open)), None);
        assert_eq!(all.of(&found(b"Elsewhere", Security::Psk)), None);
    }

    #[test]
    fn the_network_joined_last_of_those_in_range_is_the_one_joined_by_itself() {
        let all = kept(&[saved(b"Office", Security::Psk, "12345678"), saved(b"Home", Security::Psk, "87654321"), saved(b"Cafe", Security::Open, "")]);
        let range = [found(b"Cafe", Security::Open), found(b"Stranger", Security::Open), found(b"Home", Security::Psk)];
        let picked = |all: &SavedNetworks, range: &[Network], left: &[Vec<u8>]| all.pick(range, left).map(|(n, f)| (n.name(), f.security));
        assert_eq!(picked(&all, &range, &[]), Some(("Home".into(), Security::Psk)), "the office, joined last, is not in range");
        assert_eq!(picked(&all, &range, &[b"Home".to_vec()]), Some(("Cafe".into(), Security::Open)), "one left is passed over");
        assert_eq!(picked(&all, &range, &[b"Home".to_vec(), b"Cafe".to_vec()]), None);
        assert_eq!(picked(&all, &[found(b"Stranger", Security::Open)], &[]), None, "none kept is in range");
        assert_eq!(picked(&all, &[], &[]), None, "nothing found yet");
        let twin = [found(b"Office", Security::Open), found(b"Cafe", Security::Owe)];
        assert_eq!(picked(&all, &twin, &[]), Some(("Cafe".into(), Security::Owe)), "a network that took a password is not joined open");
        let mut again = all.clone();
        again.remember(saved(b"Cafe", Security::Open, ""));
        assert_eq!(picked(&again, &range, &[]), Some(("Cafe".into(), Security::Open)), "joined again, it comes first");
    }

    #[test]
    fn a_network_not_to_be_joined_by_itself_is_passed_over_and_its_choices_are_kept() {
        let mut all = kept(&[saved(b"Home", Security::Psk, "87654321"), saved(b"Cafe", Security::Open, "")]);
        let range = [found(b"Cafe", Security::Open), found(b"Home", Security::Psk)];
        all.set_auto_join(b"Home", false);
        all.set_random_mac(b"Cafe", false);
        assert_eq!(all.pick(&range, &[]).map(|(n, _)| n.name()), Some("Cafe".into()));
        let back = SavedNetworks::read(&all.text()).unwrap();
        assert!(!back.get(b"Home").unwrap().auto_join && back.get(b"Home").unwrap().random_mac);
        assert!(!back.get(b"Cafe").unwrap().random_mac && back.get(b"Cafe").unwrap().auto_join);
    }

    #[test]
    fn a_network_kept_before_its_choices_were_is_joined_by_itself_with_a_random_mac() {
        let all = SavedNetworks::read(r#"{ "networks": [{ "ssid": "4f70656e", "security": "open" }] }"#).unwrap();
        assert!(all.all()[0].random_mac && all.all()[0].auto_join);
    }

    #[test]
    fn each_network_sees_a_mac_address_of_its_own_that_stays() {
        let home = network_mac(b"key", b"Home");
        assert_eq!(home, network_mac(b"key", b"Home"), "the same each time");
        assert_ne!(home, network_mac(b"key", b"Office"), "another for another network");
        assert_ne!(home, network_mac(b"other key", b"Home"), "another on another phone");
        assert_eq!(home[0] & 0x03, 0x02, "locally administered, for one interface");
        assert_eq!(mac_text([0x02, 0x0a, 0xf5, 0, 0x1b, 0xff]), "02:0a:f5:00:1b:ff");
    }

    #[test]
    fn networks_that_hide_their_names_are_the_ones_a_scan_asks_for() {
        let all = kept(&[Saved { hidden: true, ..saved(b"Attic", Security::Psk, "12345678") }, saved(b"Home", Security::Psk, "87654321")]);
        assert_eq!(all.hidden(), [b"Attic".to_vec()]);
        assert!(SavedNetworks::default().hidden().is_empty());
    }

    #[test]
    fn what_is_printed_of_a_network_leaves_its_password_out() {
        let printed = format!("{:?}", kept(&[saved(b"Home", Security::Psk, "hunter2-hunter2")]));
        assert!(!printed.contains("hunter2"), "{printed}");
        assert!(printed.contains("Secret(15 characters)"), "{printed}");
    }
}
