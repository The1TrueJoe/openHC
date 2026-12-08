//! CA-1 install and return-to-factory over SSH. See `core::ca1` for the two
//! install stages, why the restore is a one-shot `factoryrestore`, and how the
//! one-shot is built.

use std::io::Write;

use anyhow::{anyhow, bail, Context, Result};
use ohc_flash_core::ca1::*;
use ohc_flash_transport::ssh::{wait_for_login, Ssh};

use crate::event::{Event, Progress};
use crate::release::Release;

const CFG: &str = "/tmp/ohc-fw_env.config";
const FAT_MNT: &str = "/tmp/ohc-fat";

fn run(ssh: &Ssh, cmd: &str) -> Result<String> {
    ssh.run(cmd, true).map_err(|e| anyhow!("{e}"))
}

/// Read a device as bytes. `Ssh::run` returns text, so it travels as hex.
fn read_bytes(ssh: &Ssh, dev: &str) -> Result<Vec<u8>> {
    let hex = run(ssh, &format!("od -An -tx1 -v {dev}"))?;
    hex.split_whitespace()
        .map(|b| u8::from_str_radix(b, 16).map_err(|e| anyhow!("{dev}: {e}")))
        .collect()
}

/// `fw_printenv`/`fw_setenv` invocations that address the right flash. Stock
/// ships a valid /etc/fw_env.config; openHC's is measured here, from the
/// environment itself, and passed with `-c`.
fn env_tools(ssh: &Ssh, p: &Progress) -> Result<(String, String)> {
    if ssh.read_file("/opt/ohc/board.env").is_none() {
        return Ok(("fw_printenv".into(), "fw_setenv".into()));
    }
    let mtd = run(ssh, "cat /proc/mtd")?;
    let (a, b) = env_devices(&mtd).context("no U-Boot environment partitions in /proc/mtd")?;
    let geo = [&a, &b]
        .iter()
        .find_map(|d| read_bytes(ssh, d).ok().and_then(|c| env_geometry(&c)))
        .context("neither U-Boot environment copy has a valid CRC; refusing to write it")?;
    p.emit(Event::detail(format!("U-Boot environment: {:#x} bytes, header {}", geo.0, geo.1)));
    ssh.put_stream(fw_env_config(&a, &b, geo.0).as_bytes(), &format!("cat > {CFG}"))
        .map_err(|e| anyhow!("{e}"))?;
    Ok((format!("fw_printenv -c {CFG}"), format!("fw_setenv -c {CFG}")))
}

fn get(ssh: &Ssh, pr: &str, k: &str) -> String {
    ssh.run(&format!("{pr} -n {k} 2>/dev/null"), false).unwrap_or_default().trim_end().to_string()
}

fn set(ssh: &Ssh, pr: &str, se: &str, k: &str, v: &str) -> Result<()> {
    if v.contains('\'') {
        bail!("{k}: value holds a single quote; not passing it through a shell");
    }
    run(ssh, &format!("{se} {k} '{v}'"))?;
    if get(ssh, pr, k) != v {
        bail!("{k} did not read back as written");
    }
    Ok(())
}

/// Delete openHC's files from the FAT partition and make the next boot run
/// Control4's `factoryrestore` once. On a box already restored, fold `bootcmd`
/// back to the literal original and remove the helper variables.
pub fn restore(ssh: &Ssh, p: &Progress) -> Result<()> {
    crate::radio::restore(ssh, p)?;
    let (pr, se) = env_tools(ssh, p)?;
    if get(ssh, &pr, "factoryrestore").is_empty() {
        bail!("this U-Boot has no `factoryrestore` command; nothing changed");
    }

    // Second run, on the restored stock box: tidy the environment.
    let held = get(ssh, &pr, STOCK_HOLD);
    if !held.is_empty() && get(ssh, &pr, "bootcmd") == HELD_BOOTCMD {
        set(ssh, &pr, &se, "bootcmd", &held)?;
        run(ssh, &format!("{se} {STOCK_HOLD}; {se} {ONCE}"))?;
        p.emit(Event::detail("bootcmd is the factory original again; helper variables removed".into()));
        return Ok(());
    }

    let orig = get(ssh, &pr, "bootcmd");
    if orig.is_empty() || orig.starts_with("run ohc_") {
        bail!("bootcmd is {orig:?}; a restore is already pending or the environment is unreadable");
    }

    // Our files first: from here on, even without the recovery, U-Boot takes the
    // stock zImage path instead of our boot.scr.
    p.emit(Event::step(format!("removing {} from {FAT_PART}", OUR_FILES.join(", "))));
    let rm = OUR_FILES.iter().map(|f| format!("{FAT_MNT}/{f}")).collect::<Vec<_>>().join(" ");
    run(ssh, &format!(
        "mkdir -p {FAT_MNT} && mount -t vfat {FAT_PART} {FAT_MNT} && rm -f {rm}; sync; umount {FAT_MNT}"
    ))?;

    p.emit(Event::step("arming a one-shot `factoryrestore` in U-Boot".into()));
    set(ssh, &pr, &se, STOCK_HOLD, &orig)?;
    set(ssh, &pr, &se, ONCE, ONCE_SCRIPT)?;
    set(ssh, &pr, &se, "bootcmd", ONCE_BOOTCMD)?;

    p.emit(Event::step("restarting into Control4's recovery".into()));
    let _ = ssh.run("(sleep 1; reboot) >/dev/null 2>&1 &", false);
    p.emit(Event::detail(
        "the recovery re-images the box from p3 (~3 min) and boots stock; run `restore` once more \
         against it to tidy U-Boot's environment"
            .into(),
    ));
    Ok(())
}

/// How long each reboot of the install may take before the flasher gives up.
const REBOOT_WAIT: u64 = 300;
const P2_MNT: &str = "/tmp/ohc-p2";

/// Install openHC on a CA-1 running stock or openHC: stage 1 here, stage 2 in
/// the RAM installer, then check U-Boot is back on boot.scr. Wipes p2, /data with
/// it, except the per-box settings in /data/ohc/*.env and root's authorized_keys,
/// which are carried over (the key that installed it still logs in).
pub fn install(ssh: &Ssh, rel: &Release, p: &Progress) -> Result<()> {
    let (ip, carry) = stage1(ssh, rel, p)?;
    p.emit(Event::step(format!("waiting up to {REBOOT_WAIT}s for the installer at {ip}")));
    let inst = wait_for_login(&ip, REBOOT_WAIT).with_context(|| {
        format!("the installer never answered SSH at {ip}; power-cycle the box and it boots as it was")
    })?;
    stage2(&inst, rel, &carry, p)?;
    p.emit(Event::step(format!("waiting up to {REBOOT_WAIT}s for openHC at {ip}")));
    let ohc = wait_for_login(&ip, REBOOT_WAIT)
        .with_context(|| format!("openHC did not answer SSH at {ip} after the install"))?;
    finish(&ohc, p)
}

/// Write `data` to `path` on the box and check it all landed.
fn put(ssh: &Ssh, data: &[u8], path: &str) -> Result<()> {
    let n = ssh.put_stream(data, &format!("cat > {path} && wc -c < {path}")).map_err(|e| anyhow!("{e}"))?;
    if n.trim() != data.len().to_string() {
        bail!("{path}: wrote {} of {} bytes", n.trim(), data.len());
    }
    Ok(())
}

fn mount_fat(ssh: &Ssh) -> Result<()> {
    run(ssh, &format!("mkdir -p {FAT_MNT} && mount -t vfat {FAT_PART} {FAT_MNT}")).map(drop)
}

fn gzip(data: &[u8]) -> Result<Vec<u8>> {
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(data)?;
    Ok(z.finish()?)
}

/// Stage 1: the installer onto p1, U-Boot's `script` pointed at it, reboot.
/// Returns the address to wait on and the files to carry into the new root.
fn stage1(ssh: &Ssh, rel: &Release, p: &Progress) -> Result<(String, Vec<(String, String)>)> {
    let kernel = rel.get("openhc-ca1-zImage").or_else(|| rel.get("zImage")).context("release has no zImage")?;
    let dtb = rel.get("c4-imx6sl-ca1.dtb").context("release has no c4-imx6sl-ca1.dtb")?;
    let tar = rel.get("rootfs.tar").context("release has no rootfs.tar (the installer is built from it)")?;
    for f in ["boot.scr", "rootfs.ext2"] {
        rel.get(f).with_context(|| format!("release has no {f}"))?;
    }

    let (pr, se) = env_tools(ssh, p)?;
    let bootcmd = get(ssh, &pr, "bootcmd");
    if bootcmd.starts_with("run ohc_") {
        bail!("U-Boot's bootcmd is {bootcmd:?}, left by a restore; run `ohc-flash restore` once more first");
    }
    if !bootcmd.contains("run loadbootscript") || !get(ssh, &pr, "loadbootscript").contains("${script}") {
        bail!("this U-Boot does not load ${{script}} from p1; nothing changed");
    }

    let net = run(ssh, "ip -4 -o addr show dev eth0; echo @; ip -4 route show default")?;
    let (addr, route) = net.split_once('@').unwrap_or((&net, ""));
    let (ip, env) = install_env(addr, route).context("eth0 has no IPv4 address to come back on")?;
    let keys = ssh.read_file("$HOME/.ssh/authorized_keys");
    let mut carry = vec![];
    for f in run(ssh, "ls /data/ohc/*.env 2>/dev/null || true")?.split_whitespace() {
        if let Some(body) = ssh.read_file(f) {
            carry.push((f.to_string(), body));
        }
    }
    if let Some(k) = &keys {
        carry.push(("/root/.ssh/authorized_keys".to_string(), k.clone()));
    }
    if !carry.is_empty() {
        let names: Vec<_> = carry.iter().map(|(f, _)| f.as_str()).collect();
        p.emit(Event::detail(format!("carrying over {}", names.join(", "))));
    }

    p.emit(Event::step("building the RAM installer from the release's rootfs.tar".into()));
    let cpio = installer_cpio(tar, &env, keys.as_deref()).map_err(|e| anyhow!(e))?;
    let initrd = uimage(UIMAGE_RAMDISK, "openHC ca1 installer", &gzip(&cpio)?);
    let script = uimage(UIMAGE_SCRIPT, "openHC ca1 installer", installer_boot_cmd().as_bytes());

    p.emit(Event::step(format!("writing the installer to {FAT_PART}")));
    mount_fat(ssh)?;
    let wrote = [(kernel, INSTALLER_KERNEL), (dtb, INSTALLER_DTB), (&initrd[..], INSTALLER_INITRD), (&script[..], INSTALLER_SCRIPT)]
        .iter()
        .try_for_each(|(d, f)| put(ssh, d, &format!("{FAT_MNT}/{f}")));
    run(ssh, &format!("sync; umount {FAT_MNT}"))?;
    wrote?;

    // Last, so a write that failed above never redirects the boot.
    p.emit(Event::step(format!("pointing U-Boot's `script` at {INSTALLER_SCRIPT} for one boot")));
    set(ssh, &pr, &se, "script", INSTALLER_SCRIPT)?;
    p.emit(Event::step("restarting into the installer".into()));
    let _ = ssh.run("(sleep 1; reboot) >/dev/null 2>&1 &", false);
    Ok((ip, carry))
}

/// Stage 2, in the installer: rootfs to p2, the carried settings into it, the
/// release's boot files onto p1, reboot.
fn stage2(ssh: &Ssh, rel: &Release, carry: &[(String, String)], p: &Progress) -> Result<()> {
    if !ssh.test(&format!("-e {INSTALLER_ENV} && touch {STAGE2_MARK}")) {
        bail!("{} is not the RAM installer (U-Boot did not run {INSTALLER_SCRIPT}); p2 untouched", ssh.host);
    }
    let rootfs = rel.get("rootfs.ext2").context("release has no rootfs.ext2")?;
    let part: u64 = run(ssh, "cat /sys/class/block/mmcblk1p2/size")?.trim().parse::<u64>()? * 512;
    if (rootfs.len() as u64) > part {
        bail!("rootfs.ext2 is {} bytes; {ROOT_PART} holds {part}", rootfs.len());
    }
    p.emit(Event::step(format!("writing rootfs.ext2 ({} MB) -> {ROOT_PART}", rootfs.len() >> 20)));
    // gunzip checks the stream's CRC, so a damaged transfer fails here.
    ssh.put_stream(&gzip(rootfs)?, &format!("gunzip -c > {ROOT_PART} && sync"))
        .map_err(|e| anyhow!("{e}"))
        .context("writing p2")?;

    if !carry.is_empty() {
        run(ssh, &format!("mkdir -p {P2_MNT} && mount {ROOT_PART} {P2_MNT}"))?;
        let r = carry.iter().try_for_each(|(f, body)| {
            let path = format!("{P2_MNT}{f}");
            run(ssh, &format!("mkdir -p \"$(dirname {path})\""))?;
            put(ssh, body.as_bytes(), &path)
        });
        run(ssh, &format!("sync; umount {P2_MNT}"))?;
        r?;
    }

    p.emit(Event::step(format!("replacing the installer on {FAT_PART} with the release's boot files")));
    let kernel = rel.get("openhc-ca1-zImage").or_else(|| rel.get("zImage")).context("release has no zImage")?;
    let dtb = rel.get("c4-imx6sl-ca1.dtb").context("release has no c4-imx6sl-ca1.dtb")?;
    let scr = rel.get("boot.scr").context("release has no boot.scr")?;
    mount_fat(ssh)?;
    // boot.scr also over the installer's script: if U-Boot's own saveenv failed,
    // `script` still names it, and it must boot p2 now.
    let r = [(kernel, "openhc-ca1-zImage"), (dtb, "c4-imx6sl-ca1.dtb"), (scr, "boot.scr"), (scr, INSTALLER_SCRIPT)]
        .iter()
        .try_for_each(|(d, f)| put(ssh, d, &format!("{FAT_MNT}/{f}")))
        .and_then(|()| {
            run(ssh, &format!("rm -f {FAT_MNT}/{INSTALLER_KERNEL} {FAT_MNT}/{INSTALLER_DTB} {FAT_MNT}/{INSTALLER_INITRD}"))
                .map(drop)
        });
    run(ssh, &format!("sync; umount {FAT_MNT}"))?;
    r?;

    p.emit(Event::step("rebooting into openHC on p2".into()));
    let _ = ssh.run("sync; (sleep 1; reboot -f) >/dev/null 2>&1 &", false);
    Ok(())
}

/// On the installed openHC: `script` back on boot.scr if U-Boot could not save
/// it, and the installer's script gone.
fn finish(ssh: &Ssh, p: &Progress) -> Result<()> {
    let (pr, se) = env_tools(ssh, p)?;
    if get(ssh, &pr, "script") != "boot.scr" {
        p.emit(Event::warn("U-Boot did not save `script`; setting it back to boot.scr".into()));
        set(ssh, &pr, &se, "script", "boot.scr")?;
    }
    mount_fat(ssh)?;
    run(ssh, &format!("rm -f {FAT_MNT}/{INSTALLER_SCRIPT}; sync; umount {FAT_MNT}"))?;
    p.emit(Event::step(format!("openHC is installed: {}", run(ssh, "uname -r")?.trim())));
    Ok(())
}
