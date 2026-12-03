//! Install *flows*: core decides, transport talks, the engine sequences.
//!
//! Each flow takes a [`transport::Ssh`], a loaded [`release::Release`], and a
//! [`event::Progress`] sink, and drives one stage of an install. The two-stage
//! network flow is split deliberately: stage 1 leaves the box rebooting into a
//! RAM installer, the caller waits for it to return, then runs stage 2. That
//! keeps the "wait for the box" policy in the front end where a user can watch.
pub mod event;
pub mod ca1;
pub mod choice;
pub mod control4;
pub mod ea;
pub mod hc250;
pub mod hc800;
pub mod iox;
pub mod mfgmode;
pub mod netboot;
pub mod network;
pub mod radio;
pub mod updates;
pub mod zipfetch;
pub mod release;

pub use choice::{Install, Zigbee};
pub use event::{Event, Progress};
pub use mfgmode::{MfgWatch, Stage};
pub use netboot::netboot;
pub use release::Release;
pub use updates::{GhRelease, latest_release};

/// The box's own return-to-stock tool (packages/restore), present on an openHC
/// built with the `restore` feature. Images from before the rename install it as
/// `ohc-restore`, so look for the current name first and fall back to the old one.
const RESTORE_BINS: [&str; 2] = ["/opt/ohc/bin/restore", "/opt/ohc/bin/ohc-restore"];

/// Where this box keeps its restore tool, or `None` if it has none.
pub(crate) fn restore_bin(ssh: &ohc_flash_transport::ssh::Ssh) -> Option<&'static str> {
    RESTORE_BINS.into_iter().find(|b| ssh.test(&format!("-x {b}")))
}

/// Shell for mounting a Control4 partition read-only without writing to it:
/// `noload` keeps ext3/ext4 from replaying a journal Control4 left needing
/// recovery; only a filesystem blkid names, without a journal, falls back to a plain `ro`.
pub fn mount_ro_sh(dev: &str, dir: &str) -> String {
    format!(
        "{{ mount -o ro,noload {dev} {dir} 2>/dev/null || {{ blkid {dev} | grep -q 'TYPE=' && ! blkid {dev} | grep -qE 'TYPE=\"ext[34]\"' && mount -o ro {dev} {dir} 2>/dev/null; }}; }}"
    )
}

#[cfg(test)]
mod mount_tests {
    #[test]
    fn noload_first_and_no_plain_ro_for_a_journal() {
        let s = super::mount_ro_sh("/dev/sda3", "/mnt/k");
        assert!(s.starts_with("{ mount -o ro,noload /dev/sda3 /mnt/k"));
        assert!(s.contains("! blkid /dev/sda3 | grep -qE 'TYPE=\"ext[34]\"' && mount -o ro"));
    }
}
