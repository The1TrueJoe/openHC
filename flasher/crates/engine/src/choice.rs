//! What goes on the box: plain openHC, openHC as a Control4 controller again,
//! or on the EA series and the HC-800 Home Assistant or Music Assistant: openhc-debian's image
//! (openHC with a Debian root) and then c4-ea-homeassistant's add-on, over SSH.
//! The front ends offer the ones that fit the board and download what they
//! need themselves, so the user never picks a file.

use std::path::PathBuf;

use anyhow::{Context, Result};
use ohc_flash_core::board::{Board, Family};
use ohc_flash_core::hc800;
use ohc_flash_transport as tp;

use crate::{updates, Event, Progress};

/// openHC with a Debian root, for the EA series and the HC-800.
pub const DEBIAN_REPO: &str = "The1TrueJoe/openhc-debian";
/// The Home Assistant and Music Assistant add-on for it.
pub const HA_REPO: &str = "The1TrueJoe/c4-ea-homeassistant";
const ADDON: &str = "openhc-ha.tar.gz";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install {
    Openhc,
    Control4,
    HomeAssistant,
    MusicAssistant,
}

impl Install {
    pub const ALL: [Install; 4] =
        [Install::Openhc, Install::Control4, Install::HomeAssistant, Install::MusicAssistant];

    /// The CLI's spelling (`--with <name>`).
    pub fn name(self) -> &'static str {
        match self {
            Install::Openhc => "openhc",
            Install::Control4 => "control4",
            Install::HomeAssistant => "home-assistant",
            Install::MusicAssistant => "music-assistant",
        }
    }

    pub fn parse(s: &str) -> Option<Install> {
        Install::ALL.into_iter().find(|i| i.name() == s)
    }

    pub fn title(self) -> &'static str {
        match self {
            Install::Openhc => "openHC",
            Install::Control4 => "Control4 controller",
            Install::HomeAssistant => "Home Assistant",
            Install::MusicAssistant => "Music Assistant only",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Install::Openhc => {
                "openHC on its own: its web page, the IO and radios over MQTT, and AirPlay 2 \
                 (and more) on every audio output. For your own home automation."
            }
            Install::Control4 => {
                "openHC, back in your Control4 project: its IO, audio and on-screen navigator \
                 through a Composer driver, which the flasher saves to your Downloads."
            }
            Install::HomeAssistant => {
                "Home Assistant and Music Assistant on the box, with its IO, Zigbee, Bluetooth \
                 and audio outputs already in them. The first start takes 20-40 minutes."
            }
            Install::MusicAssistant => {
                "Music Assistant on the box, playing to its audio outputs, without Home \
                 Assistant. The first start takes about 15 minutes."
            }
        }
    }

    /// Whether the board can run it: openhc-debian's boards. The CA-1 (one
    /// armv7 core, 1 GB) cannot run Home Assistant.
    pub fn fits(self, board: &Board) -> bool {
        match self {
            Install::Openhc | Install::Control4 => true,
            Install::HomeAssistant | Install::MusicAssistant => {
                matches!(board.family, Family::Ea | Family::Hc)
            }
        }
    }

    /// What this choice adds to the method's plan (the dry run and the GUI's
    /// list): openhc-debian's root and first boot, then the add-on.
    pub fn steps(self, board: &Board) -> Vec<String> {
        if self.addon().is_none() {
            return Vec::new();
        }
        let mut v = Vec::new();
        if board.family == Family::Hc {
            v.push(format!(
                "write openhc-debian's root as a file on Control4's root partition ({}), beside Control4's own files",
                hc800::VENDOR_ROOT_PART
            ));
            v.push("reboot into openhc-debian once: its first boot unpacks the root (5-10 minutes)".into());
            v.push("once it answers, make it the GRUB default".into());
        }
        v.push(format!("add {} over SSH (Debian packages and Python: a few minutes)", self.title()));
        v
    }

    /// The image's repository and its zip names' prefix.
    pub fn image(self) -> (&'static str, &'static str) {
        match self {
            Install::Openhc | Install::Control4 => (updates::REPO, "openhc"),
            Install::HomeAssistant | Install::MusicAssistant => (DEBIAN_REPO, "openhc-debian"),
        }
    }

    /// The add-on's mode (its install.sh argument), for the choices that add
    /// one once the image is up.
    pub fn addon(self) -> Option<&'static str> {
        match self {
            Install::HomeAssistant => Some("home-assistant"),
            Install::MusicAssistant => Some("music-assistant"),
            _ => None,
        }
    }

    /// On the freshly installed box: download the add-on and run its installer
    /// (Debian packages and Python, a few minutes; the apps then install
    /// themselves on their first start).
    pub fn install_addon(self, ssh: &tp::Ssh, p: &Progress) -> Result<()> {
        let Some(mode) = self.addon() else { return Ok(()) };
        p.emit(Event::step(format!("downloading the {} add-on", self.title())));
        let (tag, asset) =
            updates::find_asset(HA_REPO, |r| r.assets.iter().find(|a| a.name == ADDON).cloned())?;
        let tmp = std::env::temp_dir().join(ADDON);
        updates::download(&asset.url, &tmp)?;
        let tar = std::fs::read(&tmp)?;
        let _ = std::fs::remove_file(&tmp);
        p.emit(Event::detail(format!("{HA_REPO} {tag}: {ADDON}")));
        p.emit(Event::step(format!(
            "adding {} to the box (Debian packages and Python: a few minutes)",
            self.title()
        )));
        // The log's tail is what an error shows, not its start.
        let out = ssh
            .put_stream(
                &tar,
                &format!(
                    "rm -rf /tmp/ohc-ha && mkdir -p /tmp/ohc-ha && tar xzf - -C /tmp/ohc-ha && \
                     {{ sh /tmp/ohc-ha/install.sh {mode} >/tmp/ohc-ha.log 2>&1; r=$?; tail -n 12 /tmp/ohc-ha.log; exit $r; }}"
                ),
            )
            .map_err(|e| anyhow::anyhow!("installing the add-on (log: /tmp/ohc-ha.log on the box): {e}"))?;
        for line in out.lines() {
            p.emit(Event::detail(line.to_string()));
        }
        Ok(())
    }

    /// Download the newest image for the board (kept in the temp dir, so a
    /// second install of the same image does not fetch it again).
    pub fn fetch_image(self, board: &Board, p: &Progress) -> Result<PathBuf> {
        let (repo, prefix) = self.image();
        let (tag, asset) = updates::find_asset(repo, |r| r.image_asset_named(prefix, board.name).cloned())
            .with_context(|| format!("no image for the {}", board.name))?;
        let dest = std::env::temp_dir().join(&asset.name);
        let have = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
        if asset.size == 0 || have != asset.size {
            p.emit(Event::step(format!("downloading {}", asset.name)));
            updates::download(&asset.url, &dest)?;
        }
        p.emit(Event::detail(format!("{repo} {tag}: {}", dest.display())));
        Ok(dest)
    }
}

/// Which Zigbee a Control4 controller's radio runs (the EA boards').
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Zigbee {
    /// openHC's zigbee-bridge: standard Zigbee 3.0 devices, on MQTT.
    #[default]
    Openhc,
    /// The radio as a Control4 Zigbee access point, for Control4's devices.
    Control4,
}

impl Zigbee {
    pub fn name(self) -> &'static str {
        match self {
            Zigbee::Openhc => "openhc",
            Zigbee::Control4 => "control4",
        }
    }

    pub fn parse(s: &str) -> Option<Zigbee> {
        [Zigbee::Openhc, Zigbee::Control4].into_iter().find(|z| z.name() == s)
    }

    /// The boards with a radio the Control4 extension can take over.
    pub fn choosable(board: &Board) -> bool {
        board.family == Family::Ea
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_assistants_are_on_the_ea_series_and_the_hc800() {
        let b = |n| ohc_flash_core::board::by_name(n).unwrap();
        assert!(Install::HomeAssistant.fits(b("ea1-v2-poe")) && Install::MusicAssistant.fits(b("ea5-v1")));
        assert!(Install::HomeAssistant.fits(b("hc800")) && Install::MusicAssistant.fits(b("hc800")));
        assert!(!Install::HomeAssistant.fits(b("ca1")) && !Install::MusicAssistant.fits(b("ca1")));
        assert!(Install::ALL.iter().all(|i| i.fits(b("ea3-v1"))));
        assert!(Install::ALL.iter().all(|i| Install::parse(i.name()) == Some(*i)));
    }

    #[test]
    fn the_assistants_list_their_debian_steps() {
        let hc = ohc_flash_core::board::by_name("hc800").unwrap();
        let st = Install::HomeAssistant.steps(hc);
        assert!(st.iter().any(|s| s.contains("/dev/sda4")) && st.iter().any(|s| s.contains("first boot")));
        assert!(Install::Openhc.steps(hc).is_empty());
    }

    #[test]
    fn the_assistants_are_the_debian_image_plus_the_add_on() {
        assert_eq!(Install::HomeAssistant.image(), (DEBIAN_REPO, "openhc-debian"));
        assert_eq!(Install::MusicAssistant.addon(), Some("music-assistant"));
        assert_eq!(Install::Control4.addon(), None);
        assert_eq!(Install::Openhc.image().0, updates::REPO);
    }
}
