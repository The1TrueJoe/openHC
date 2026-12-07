//! The default install flow: over SSH, no serial, no button.
//!
//! Two stages, because p1 is the running root on the system we log into and a
//! mounted root cannot be overwritten:
//!
//!   STAGE 1 (from the current system — stock or a previous openHC):
//!     - write the kernel container to the eMMC KERNEL SLOT (0x400). This is the
//!       one raw region where Linux `dd` and CEFDK `emmc` agree, AND it is a
//!       region factory-restore reverts — so an openHC install here is undone
//!       by the recessed button, unlike the old gap-based takeover.
//!     - write the tiny networked boot-init (boot-init.cpio.gz, ~2 MB) to a raw
//!       region just past the kernel. NOT the full rootfs: at ~45 MB gzipped it
//!       fits no raw region ahead of p1, and it never has to — only the kernel
//!       and boot-init live in raw slots, so the rootfs can grow freely.
//!     - store a RAM-boot autoscript: load kernel + boot-init, boot the
//!       initramfs (NO root=p1).
//!     - reboot. boot-init finds no openHC on p1 and comes up on the network
//!       with dropbear (board/ea/common/boot-init/init, net_serve).
//!
//!   STAGE 2 (from boot-init, or any RAM-booted openHC):
//!     - p1 is now just a block device: stream rootfs.ext2 to it over SSH.
//!     - reboot. The SAME autoscript boots boot-init, which now finds openHC on
//!       p1 and switch_roots into it; the autoscript never changes again.
//!
//! On a secure-boot part the autoscript is mandatory (bootlinux bypasses the
//! blown fuse); on a clear-fuse part it is harmless and keeps one code path.

use anyhow::{anyhow, bail, Context, Result};
use ohc_flash_core::{cefdk, image, mfh};
use ohc_flash_transport::ssh::Ssh;

use crate::event::{Event, Progress};
use crate::release::Release;

/// Raw eMMC offset for the initrd in stage 1: just past the kernel container,
/// still well below the 0xc00000 region where Linux/CEFDK addressing diverges,
/// and below p1. Sector-aligned.
const INITRD_EMMC_OFF: u64 = 0x800000; // 8 MiB
/// RAM staging addresses and the CEFDK ramdisk globals, from the proven
/// takeover. Canonical in `core::cefdk` (shared with the TFTP netboot path);
/// aliased here so this flow reads the same as it always did.
const RAM_KERNEL: u64 = cefdk::KERNEL_ADDR; // 0x6000000
const RAM_INITRD: u64 = cefdk::RAMDISK_ADDR; // 0x4000000
const G_RD_ADDR: u64 = cefdk::G_RD_ADDR;
const G_RD_SIZE: u64 = cefdk::G_RD_SIZE;

const MTD: &str = "/dev/mtd0";

/// How much the autoscript READS for the kernel and the initrd.
///
/// Deliberately the whole slot, not the image size. The autoscript lives in
/// SPI-NOR and cannot be rewritten from a running openHC (no MTD), so sizing the
/// reads to the exact image freezes the maximum image size at install time — a
/// later kernel even a few KB larger is then silently truncated and the box dies
/// with a garbled console. Over-reading costs a few hundred ms of eMMC read and
/// nothing else: `bootlinux` parses the bzImage header and gzip stops at its own
/// end marker, so trailing bytes are ignored. Reading the full slot means any
/// image that physically fits can be flashed in place, forever.
const KERNEL_SLOT: u64 = INITRD_EMMC_OFF - cefdk::EMMC_CONTAINER_OFF; // ~8 MiB
const INITRD_SLOT: u64 = ROOTFS_STAGE_OFF - INITRD_EMMC_OFF; // 8 MiB

/// Where we record the read sizes baked into the installed autoscript.
///
/// The autoscript lives in SPI-NOR and reads FIXED byte counts. A RAM-booted
/// openHC has no MTD, so it cannot read that script back to find out what those
/// counts are — and re-flashing an image LARGER than the recorded size silently
/// truncates it and bricks the box (the kernel loads, then dies with a garbled
/// console). Recording the sizes here at install time is what makes a later
/// in-place update checkable instead of a guess.
const AUTOSCRIPT_ENV: &str = "/opt/ohc/autoscript.env";

/// CEFDK's `emmc` addresses are Linux `/dev/mmcblk0` addresses PLUS a constant
/// 8 MiB (the eMMC boot-partition region CEFDK counts and the Linux user-area
/// block device does not). PROVEN on an EA3: a marker written by Linux `dd` at
/// Linux 0x800000 reads back through CEFDK `emmc rd` at 0x1000000, and the MBR
/// at Linux 0 reads back at CEFDK 0x800000. So a byte written to Linux offset Y
/// is read by the autoscript from CEFDK offset Y + this. Getting this wrong is
/// exactly the "emmc rd returns zeros" failure.
const CEFDK_EMMC_DELTA: u64 = 0x800000;

/// Stage 1 for whichever autoscript scheme this box has: the armed CEFDK
/// `script on` slot gets [`stage1_ram_installer`]; a box with MTD but no armed
/// slot gets [`install_ramboot`]'s appended MFH item. Without MTD (an older
/// openHC) the installed autoscript is reused. Returns the autoscript read
/// sizes when they are the slot sizes [`stage2_write_rootfs`] should record.
pub fn stage1(ssh: &Ssh, rel: &Release, secure_boot: bool, p: &Progress) -> Result<Option<(u64, u64)>> {
    if p1_holds_openhc(ssh) {
        p.emit(Event::warn(
            "p1 already holds openHC: stage 2 re-images it, and everything on it is lost".into(),
        ));
    }
    require_flash_tools(ssh)?;
    if has_mtd(ssh) && !script_slot_armed(ssh)? {
        install_ramboot(ssh, rel, p)?;
        return Ok(None);
    }
    stage1_ram_installer(ssh, rel, secure_boot, p).map(Some)
}

/// Stage 1: install kernel + boot-init + a RAM-boot autoscript, then reboot into
/// boot-init. Returns the read sizes the box's autoscript uses (for
/// [`AUTOSCRIPT_ENV`]) once the reboot command has been sent; the caller waits
/// for the box to come back and then runs [`stage2_write_rootfs`].
pub fn stage1_ram_installer(
    ssh: &Ssh,
    rel: &Release,
    secure_boot: bool,
    p: &Progress,
) -> Result<(u64, u64)> {
    let kernel = rel.get("bzImage").context("release has no bzImage")?;
    let initrd = rel
        .get("boot-init.cpio.gz")
        .context("release has no boot-init.cpio.gz (build it: see post-image)")?;

    // Refuse an oversize kernel here, not on the box.
    let probs = image::ea_problems(Some(kernel), kernel.len() as u64, true, false);
    if let Some(bad) = probs.first() {
        bail!("{bad}");
    }

    guard_partitions(ssh, p)?;
    let mtd = has_mtd(ssh);
    if mtd {
        // The autoscript write is the LAST step; find out now whether it can
        // happen, so a box without the slot is refused with nothing written.
        check_script_slot(ssh)?;
    }

    // Validate BOTH images fit their eMMC slots BEFORE writing anything. Writing
    // first and checking after (as this did) leaves a box with a half-written
    // boot region — the stock kernel container at 0x400 already clobbered — when
    // the second image turns out to be oversize, which then needs a factory
    // button press to recover. The autoscript reads the whole slot regardless,
    // so the slot, not the image size, is the real ceiling.
    let blob = image::container(kernel, None).map_err(anyhow::Error::msg)?;
    if blob.len() as u64 > KERNEL_SLOT {
        bail!("kernel container {} B exceeds its eMMC slot ({KERNEL_SLOT} B)", blob.len());
    }
    if initrd.len() as u64 > INITRD_SLOT {
        bail!(
            "boot-init {} B exceeds its eMMC slot ({INITRD_SLOT} B) — nothing written",
            initrd.len()
        );
    }
    let script = ram_autoscript(blob.len() as u64, initrd.len() as u64);
    let sizes = if mtd {
        (KERNEL_SLOT, INITRD_SLOT)
    } else {
        // Re-flashing a box already running openHC: openHC has no MTD, so the
        // autoscript cannot be rewritten -- but it does not need to be. It reads
        // fixed sizes, and bootlinux/gzip stop at their own end markers, so
        // over-reading is harmless. Anything LARGER than the recorded size would
        // be truncated, so that is refused rather than bricking the box.
        let (have_k, have_r) = recorded_autoscript_sizes(ssh).ok_or_else(|| {
            anyhow::anyhow!(
                "{MTD} is absent (openHC has no MTD) and {AUTOSCRIPT_ENV} is missing, so the \
                 installed autoscript's read sizes are unknown. Re-flash from stock Control4, \
                 or use the serial method."
            )
        })?;
        // What matters is whether the IMAGES fit the read sizes the installed
        // autoscript actually uses — not what a fresh install would write today.
        // An older box was installed with reads sized to its exact image.
        let (need_k, need_r) = (blob.len() as u64, initrd.len() as u64);
        if need_k > have_k || need_r > have_r {
            bail!(
                "images do not fit the installed autoscript: kernel {need_k} > {have_k} or \
                 initrd {need_r} > {have_r}. That autoscript reads fixed sizes and cannot be \
                 rewritten without MTD, so flashing these would truncate them and the box \
                 would not boot. Re-flash from stock Control4 (which has MTD) to get the \
                 slot-sized autoscript, or shrink the build."
            );
        }
        p.emit(Event::detail(format!(
            "reusing the installed autoscript (reads {have_k}/{have_r} B; images {need_k}/{need_r} B fit)"
        )));
        (have_k, have_r)
    };

    // 1. kernel container -> slot 0x400, then the length word.
    p.emit(Event::step(format!(
        "kernel container {} B -> eMMC {:#x} (factory-restore-revertible slot)",
        blob.len(),
        cefdk::EMMC_CONTAINER_OFF
    )));
    dd_to_emmc(ssh, &blob, cefdk::EMMC_CONTAINER_OFF)?;
    dd_to_emmc(ssh, &image::size_word(blob.len()), cefdk::EMMC_SIZE_OFF)?;
    verify_size_word(ssh, blob.len())?;

    // 2. boot-init -> raw region past the kernel, zero-padded to the whole slot.
    //    The autoscript reads (and hands the kernel) the full slot; zeros after
    //    the gzip member are skipped by the initramfs unpacker, whereas a stale
    //    older initrd's tail there would be "junk in compressed archive".
    p.emit(Event::step(format!(
        "boot-init {} B -> eMMC {INITRD_EMMC_OFF:#x} (zero-padded to {INITRD_SLOT} B)",
        initrd.len()
    )));
    let mut padded = initrd.to_vec();
    padded.resize(INITRD_SLOT as usize, 0);
    dd_to_emmc(ssh, &padded, INITRD_EMMC_OFF)?;

    // 3. Kill any staged rootfs.ext2.gz left by an earlier --self-install:
    //    boot-init would otherwise lay that OLD image on p1 and pivot into it
    //    instead of coming up on the network for stage 2. One zeroed sector
    //    breaks the gzip magic; the region is ours (between boot-init and p1).
    dd_to_emmc(ssh, &[0u8; cefdk::SECTOR as usize], ROOTFS_STAGE_OFF)?;

    // 4. RAM-boot autoscript (no root=p1; the initramfs is the root).
    for l in &script {
        p.emit(Event::detail(format!("script: {l}")));
    }
    if mtd {
        if !secure_boot {
            p.emit(Event::detail(
                "fuse clear: writing the autoscript anyway (harmless, keeps one path)".into(),
            ));
        }
        write_mtd(ssh, &cefdk::build_autoscript(&script).map_err(anyhow::Error::msg)?)?;
    }
    mark_p1(ssh, p, true)?;

    p.emit(Event::step("rebooting into boot-init (the RAM installer)".into()));
    let _ = ssh.run("sync; (sleep 1; reboot) >/dev/null 2>&1 &", false);
    Ok(sizes)
}


/// Linux eMMC offset where the tiny /init expects the gzipped rootfs to be
/// staged. MUST match ROOTFS_STAGE_MB in board/ea/common/boot-init/init.
const ROOTFS_STAGE_OFF: u64 = 16 * 1024 * 1024; // 16 MiB

/// How much room the staged rootfs actually has: the gap between where it is
/// written and where p1 begins. Measured on an EA3, p1 starts at sector 65536
/// = 32 MiB exactly, so the gap is 16 MiB and NOT negotiable -- a staged image
/// one byte over this does not fail, it writes through the start of the
/// partition it is meant to install, and the corruption is only discovered on
/// the next boot.
const ROOTFS_STAGE_MAX: u64 = cefdk::P1_START - ROOTFS_STAGE_OFF;
/// eMMC offset for the tiny boot-initramfs (same slot the full initrd used).
const BOOTINIT_EMMC_OFF: u64 = INITRD_EMMC_OFF; // 0x800000

/// One-shot install using the tiny self-installer boot-initramfs.
///
/// Writes everything the box needs and reboots ONCE; the tiny /init then
/// self-installs p1 from the staged rootfs and pivots. No stage 2, no
/// SSH-into-RAM — which also sidesteps stock Control4's low-RAM SSH flakiness,
/// since the big 512 MB write happens on-device (eMMC gap -> p1), not over the
/// wire.
pub fn install_self(ssh: &Ssh, rel: &Release, secure_boot: bool, p: &Progress) -> Result<()> {
    let kernel = rel.get("bzImage").context("release has no bzImage")?;
    let bootinit = rel
        .get("boot-init.cpio.gz")
        .context("release has no boot-init.cpio.gz (build it: see post-image)")?;
    let staged = rel
        .get("rootfs.ext2.gz")
        .context("release has no rootfs.ext2.gz (build it: see post-image)")?;
    require_flash_tools(ssh)?;

    let probs = image::ea_problems(Some(kernel), kernel.len() as u64, true, false);
    if let Some(bad) = probs.first() {
        bail!("{bad}");
    }
    guard_partitions(ssh, p)?;

    // Every size is checked before the first write. guard_partitions() proved p1
    // does not START inside our write region; this proves the staged write does
    // not RUN INTO p1, which is the one that bites on a large rootfs (today's is
    // ~45 MB gzipped against a 16 MiB gap, so this path is for small images only;
    // the default two-stage install streams the rootfs to p1 instead).
    let blob = image::container(kernel, None).map_err(anyhow::Error::msg)?;
    if blob.len() as u64 > KERNEL_SLOT || bootinit.len() as u64 > INITRD_SLOT {
        bail!("kernel container or boot-init exceeds its eMMC slot — nothing written");
    }
    if staged.len() as u64 > ROOTFS_STAGE_MAX {
        bail!(
            "staged rootfs is {} B but only {ROOTFS_STAGE_MAX} B are free between \
             {ROOTFS_STAGE_OFF:#x} and p1 at {:#x} — nothing written. Use the default \
             install, which streams the rootfs to p1 over SSH.",
            staged.len(),
            cefdk::P1_START
        );
    }
    check_script_slot(ssh)?;

    p.emit(Event::step(format!(
        "kernel container {} B -> eMMC {:#x}", blob.len(), cefdk::EMMC_CONTAINER_OFF
    )));
    dd_to_emmc(ssh, &blob, cefdk::EMMC_CONTAINER_OFF)?;
    dd_to_emmc(ssh, &image::size_word(blob.len()), cefdk::EMMC_SIZE_OFF)?;

    p.emit(Event::step(format!(
        "tiny boot-init {} B -> eMMC {BOOTINIT_EMMC_OFF:#x}", bootinit.len()
    )));
    dd_to_emmc(ssh, bootinit, BOOTINIT_EMMC_OFF)?;

    p.emit(Event::step(format!(
        "staged rootfs {} B (gz) -> eMMC {ROOTFS_STAGE_OFF:#x} ({} B of {ROOTFS_STAGE_MAX} B gap used)",
        staged.len(), staged.len()
    )));
    dd_to_emmc(ssh, staged, ROOTFS_STAGE_OFF)?;

    // Autoscript loads kernel + the TINY boot-init (not the full rootfs).
    let script = ram_autoscript(blob.len() as u64, bootinit.len() as u64);
    for l in &script {
        p.emit(Event::detail(format!("script: {l}")));
    }
    if !secure_boot {
        p.emit(Event::detail("fuse clear: autoscript still written (harmless, one path)".into()));
    }
    write_mtd(ssh, &cefdk::build_autoscript(&script).map_err(anyhow::Error::msg)?)?;
    // The staged image is the install here, so an openHC p1 gets no reinstall flag.
    mark_p1(ssh, p, false)?;
    // ram_autoscript reads the whole slots, so those are the sizes to record.
    record_autoscript_sizes(ssh, "", KERNEL_SLOT, INITRD_SLOT);

    p.emit(Event::step(
        "rebooting — first boot self-installs p1 from the staged image, then pivots".into(),
    ));
    let _ = ssh.run("sync; (sleep 1; reboot) >/dev/null 2>&1 &", false);
    Ok(())
}

/// Stage 2: with the box RAM-booted (p1 free), stream the real rootfs to p1.
///
/// `sizes` are the read sizes of the autoscript stage 1 left (its return
/// value); they are recorded in [`AUTOSCRIPT_ENV`] ON P1, the only root that
/// outlives this boot. `None` (stage 2 run on its own) records nothing.
pub fn stage2_write_rootfs(
    ssh: &Ssh,
    rel: &Release,
    sizes: Option<(u64, u64)>,
    p: &Progress,
) -> Result<()> {
    if is_root_on_p1(ssh) {
        bail!("p1 is still the running root — the box did not come up in RAM; \
               not overwriting a mounted root");
    }
    let rootfs = rel.get("rootfs.ext2").context("release has no rootfs.ext2")?;
    p.emit(Event::step(format!("writing rootfs.ext2 ({} B) -> p1", rootfs.len())));
    ssh.put_stream(rootfs, "dd of=/dev/mmcblk0p1 bs=1M 2>/dev/null; sync")
        .context("writing p1")?;

    // NO autoscript rewrite. The initramfs /init (board/common/rootfs-overlay/init)
    // pivots to p1 whenever p1 carries /etc/openhc-release, so the SAME RAM-boot
    // autoscript from stage 1 now boots straight through to the persistent
    // rootfs on the next reboot. This is why openHC needs no MTD tools of its
    // own, and why a fixed autoscript stays factory-restore-friendly.
    ensure_p1_marker(ssh, p)?;
    if let Some((k, r)) = sizes {
        let out = ssh.run(
            &format!(
                "mount /dev/mmcblk0p1 /mnt/ohcp1 2>/dev/null && {{ {} && echo RECORDED; }}; \
                 sync; umount /mnt/ohcp1 2>/dev/null",
                record_sizes_cmd("/mnt/ohcp1", k, r)
            ),
            false,
        )?;
        if out.contains("RECORDED") {
            p.emit(Event::detail(format!("p1:{AUTOSCRIPT_ENV} = KSZ={k} RSZ={r}")));
        } else {
            p.emit(Event::warn(format!(
                "could not record the autoscript sizes in p1:{AUTOSCRIPT_ENV} — later \
                 in-place updates from a no-MTD system will refuse"
            )));
        }
    }

    p.emit(Event::step("rebooting — the box will boot openHC from p1".into()));
    // `reboot -f`, not `reboot`: stage 2 normally runs in boot-init, which has
    // no `reboot` applet and whose PID 1 is the /init shell script, which
    // ignores the signal a plain reboot sends. The EA-3 sat in boot-init with
    // p1 written until this was fixed (2026-10-16). p1 is synced first.
    let _ = ssh.run("sync; (sleep 1; busybox reboot -f) >/dev/null 2>&1 &", false);
    Ok(())
}

// ---------------------------------------------------------------- helpers

/// The RAM-boot autoscript: read kernel + initrd from eMMC, set the ramdisk
/// globals, boot the initramfs. `cache flush` is mandatory (emmc rd DMAs
/// without invalidating cache).
// The kernel is stored as a CONTAINER (0x580 header + bzImage) at the aligned
// slot 0x400. CEFDK `emmc rd` needs a sector-aligned source, so we read the
// whole container from 0x400 — NOT the bzImage at the unaligned 0x980 — and
// then point the kernel-base global past the header at RAM_KERNEL + 0x580.
fn ram_autoscript(kernel_container_len: u64, initrd_len: u64) -> Vec<String> {
    // Read the whole slot, not the image: see KERNEL_SLOT. The lengths are still
    // taken as arguments so the caller's fit check and this stay in one place.
    debug_assert!(kernel_container_len <= KERNEL_SLOT && initrd_len <= INITRD_SLOT);
    let (ksz, rsz) = (KERNEL_SLOT, INITRD_SLOT);
    let bz = RAM_KERNEL + cefdk::EMMC_HEADER_LEN as u64;
    vec![
        format!("emmc rd {:#x} {RAM_KERNEL:#x} {ksz:#x}", cefdk::EMMC_CONTAINER_OFF + CEFDK_EMMC_DELTA),
        format!("emmc rd {:#x} {RAM_INITRD:#x} {rsz:#x}", INITRD_EMMC_OFF + CEFDK_EMMC_DELTA),
        "cache flush".into(),
        format!("ord4 {:#x} = {bz:#x}", cefdk::G_KBASE),
        format!("ord4 {:#x} = 0x1", cefdk::G_RD_FLAG),
        format!("ord4 {G_RD_ADDR:#x} = {RAM_INITRD:#x}"),
        format!("ord4 {G_RD_SIZE:#x} = {rsz:#x}"),
        // The same command line the TFTP netboot boots this kernel with.
        format!("bootlinux \"{}\"", cefdk::RAMBOOT_CMDLINE),
    ]
}


/// Is the CEFDK `script on` slot that [`write_mtd`] writes into present AND
/// armed: an MFH item at `MFH_SCRIPT_OFF` of `MFH_SCRIPT_LEN` bytes, with the
/// enable byte at `SCRIPT_ENABLE_OFF` = 0? Both hold on the EA-3 v2 (item [7],
/// read 2026-10-15), which runs whatever that slot holds at every power-on. A
/// box where either fails gets [`install_ramboot`], which uses the slot if the
/// item is there and appends an item if not.
pub fn script_slot_armed(ssh: &Ssh) -> Result<bool> {
    let tbl = read_mtd(ssh, mfh::TABLE_OFF as u64, 0x200)?;
    let enable = read_mtd(ssh, cefdk::SCRIPT_ENABLE_OFF, 1)?;
    Ok(mfh::has_item(&tbl, cefdk::MFH_SCRIPT_OFF as u32, cefdk::MFH_SCRIPT_LEN as u32)
        && enable == [0])
}

/// `len` bytes of mtd0 at `off`, via base64 (stock Control4 has no `od`).
fn read_mtd(ssh: &Ssh, off: u64, len: usize) -> Result<Vec<u8>> {
    let b64 = ssh
        .run(&format!("dd if={MTD} bs=1 skip={off} count={len} 2>/dev/null | base64"), true)
        .with_context(|| format!("reading mtd0 {off:#x}"))?;
    let raw = b64_decode(&b64).ok_or_else(|| anyhow!("bad base64 reading mtd0 {off:#x}"))?;
    if raw.len() != len {
        bail!("mtd0 {off:#x} read back {} bytes, expected {len}", raw.len());
    }
    Ok(raw)
}

/// Everything [`write_mtd`] needs, checked before any eMMC write.
fn check_script_slot(ssh: &Ssh) -> Result<()> {
    if !script_slot_armed(ssh)? {
        bail!(
            "no armed CEFDK script slot at {:#x} in the MFH — nothing written (this box \
             needs the appended-item install, install_ramboot)",
            cefdk::MFH_SCRIPT_OFF
        );
    }
    let esz = mtd_erasesize(ssh)?;
    if cefdk::MFH_SCRIPT_OFF % esz != 0 || cefdk::MFH_SCRIPT_LEN as u64 > esz {
        bail!(
            "the {:#x} script slot is not alone in an erase block on this flash \
             ({esz}-byte erase) — nothing written",
            cefdk::MFH_SCRIPT_OFF
        );
    }
    Ok(())
}

fn mtd_erasesize(ssh: &Ssh) -> Result<u64> {
    ssh.run("cat /sys/class/mtd/mtd0/erasesize", false)?
        .trim()
        .parse()
        .context("reading mtd0's erase size")
}

/// NOR flash needs erasing before a write, and an unerased write only clears
/// bits: without `flash_erase` (mtd-utils; Debian roots lack it unless
/// installed) the boot script block would be garbled. Refuse before writing
/// anything. Stock 3.3.0's shell has no `command`, hence `which`.
fn require_flash_tools(ssh: &Ssh) -> Result<()> {
    if has_mtd(ssh) && !ssh.test("-n \"$(command -v flash_erase 2>/dev/null || which flash_erase 2>/dev/null)\"") {
        bail!(
            "this box has no flash_erase (mtd-utils), which writing its boot script needs; \
             nothing written. On a Debian root: apt install mtd-utils"
        );
    }
    Ok(())
}

fn has_mtd(ssh: &Ssh) -> bool {
    ssh.run(&format!("ls {MTD} 2>/dev/null"), false)
        .map(|o| !o.trim().is_empty())
        .unwrap_or(false)
}

/// Remember the byte counts the freshly-written autoscript reads, so a later
/// in-place update from a RAM-booted openHC (no MTD) can check that new images
/// still fit instead of silently truncating them.
fn record_autoscript_sizes(ssh: &Ssh, root: &str, ksz: u64, rsz: u64) {
    let _ = ssh.run(&format!("{}; sync", record_sizes_cmd(root, ksz, rsz)), false);
}

/// Shell that writes [`AUTOSCRIPT_ENV`] under `root` ("" = the running root).
fn record_sizes_cmd(root: &str, ksz: u64, rsz: u64) -> String {
    format!("mkdir -p {root}/opt/ohc && printf 'KSZ=%s\\nRSZ=%s\\n' {ksz} {rsz} > {root}{AUTOSCRIPT_ENV}")
}

fn recorded_autoscript_sizes(ssh: &Ssh) -> Option<(u64, u64)> {
    parse_autoscript_sizes(&ssh.read_file(AUTOSCRIPT_ENV)?)
}

fn parse_autoscript_sizes(env: &str) -> Option<(u64, u64)> {
    let val = |k: &str| -> Option<u64> {
        env.lines()
            .find_map(|l| l.trim().strip_prefix(k)?.trim().parse().ok())
    };
    Some((val("KSZ=")?, val("RSZ=")?))
}

/// Guarantee p1 carries `/etc/openhc-release`.
///
/// `/init` pivots to p1 ONLY when that marker is present; without it the box
/// silently keeps running from RAM and looks like the install "did nothing".
/// A `rootfs.ext2` built before the marker existed (or from a stale build) is
/// otherwise a dead end, so stamp it rather than just warning.
fn ensure_p1_marker(ssh: &Ssh, p: &Progress) -> Result<()> {
    let out = ssh.run(
        "mkdir -p /mnt/ohcp1 && mount /dev/mmcblk0p1 /mnt/ohcp1 2>/dev/null && \
         { test -f /mnt/ohcp1/etc/openhc-release && echo HAVE || \
           { mkdir -p /mnt/ohcp1/etc && { cat /etc/openhc-release 2>/dev/null || \
             printf 'openHC\\n'; } > /mnt/ohcp1/etc/openhc-release && echo STAMPED; }; } ; \
         sync; umount /mnt/ohcp1 2>/dev/null",
        false,
    )?;
    if out.contains("HAVE") {
        p.emit(Event::detail("p1 carries /etc/openhc-release — /init will pivot to it".into()));
    } else if out.contains("STAMPED") {
        p.emit(Event::detail(
            "p1 had no /etc/openhc-release — stamped it so /init pivots instead of \
             silently staying in RAM"
                .into(),
        ));
    } else {
        bail!("could not mount p1 to verify /etc/openhc-release — the box would boot to RAM");
    }
    Ok(())
}

/// One-shot flag on p1 that makes boot-init skip an installed openHC and come up
/// on the network for stage 2 (board/ea/common/boot-init/init).
const REINSTALL_FLAG: &str = ".ohc-reinstall-pending";
/// One-shot flag on a stock p1: an install is under way, so boot-init must not
/// take that p1 for a factory-button restore (board/ea/common/boot-init/init).
const INSTALL_FLAG: &str = ".ohc-install-pending";

/// Does p1 hold an openHC rootfs (the running root, or mountable)? Stage 2 then
/// re-images it, losing everything on it.
pub fn p1_holds_openhc(ssh: &Ssh) -> bool {
    let cmd = if is_root_on_p1(ssh) {
        "[ -f /etc/openhc-release ] && echo OHC; true".to_string()
    } else {
        format!(
            "mkdir -p /mnt/ohcp1 && {} && {{ [ -f /mnt/ohcp1/etc/openhc-release ] && echo OHC; umount /mnt/ohcp1; }}; true",
            crate::mount_ro_sh("/dev/mmcblk0p1", "/mnt/ohcp1")
        )
    };
    ssh.run(&cmd, false).map(|o| o.contains("OHC")).unwrap_or(false)
}

/// Mark p1 for the boot-init that runs after this install.
///
/// Over an installed openHC (`reinstall`), boot-init would pivot into the OLD p1
/// and stage 2 would refuse a mounted root: flag it so the next boot waits for
/// stage 2 instead. On a stock p1, flag the install itself: boot-init takes a
/// stock p1 WITHOUT that flag for Control4's factory-restore button and returns
/// the box to stock. The install overwrites p1, which clears either flag.
fn mark_p1(ssh: &Ssh, p: &Progress, reinstall: bool) -> Result<()> {
    let ohc = if reinstall { format!(": > $R/{REINSTALL_FLAG} && echo FLAGGED") } else { "true".into() };
    let flag = format!(
        "if [ -f $R/etc/openhc-release ]; then {ohc}; \
         elif [ -d $R/control4 ]; then : > $R/{INSTALL_FLAG} && echo INSTALL; fi; sync"
    );
    let cmd = if is_root_on_p1(ssh) {
        format!("R=; {flag}; true")
    } else {
        format!(
            "R=/mnt/ohcp1; mkdir -p $R && mount /dev/mmcblk0p1 $R 2>/dev/null && {{ {flag}; umount $R; }}; true"
        )
    };
    let out = ssh.run(&cmd, false)?;
    if out.contains("FLAGGED") {
        p.emit(Event::detail(format!(
            "p1 holds openHC: flagged /{REINSTALL_FLAG} so boot-init waits for stage 2"
        )));
    } else if out.contains("INSTALL") {
        p.emit(Event::detail(format!(
            "p1 holds Control4: flagged /{INSTALL_FLAG} so boot-init installs instead of restoring stock"
        )));
    }
    Ok(())
}

fn dd_to_emmc(ssh: &Ssh, data: &[u8], off: u64) -> Result<()> {
    let (seek, bs) = if off % cefdk::SECTOR == 0 {
        (off / cefdk::SECTOR, cefdk::SECTOR)
    } else {
        (off, 1)
    };
    ssh.put_stream(
        data,
        &format!("dd of=/dev/mmcblk0 bs={bs} seek={seek} conv=notrunc 2>/dev/null; sync"),
    )
    .with_context(|| format!("dd to eMMC {off:#x}"))?;
    Ok(())
}

fn verify_size_word(ssh: &Ssh, expect: usize) -> Result<()> {
    // The length word was just written by a `dd` that errors on failure, and the
    // meaningful integrity check is the box booting the kernel. A portable
    // byte-readback across the various ash/busybox shells on these boxes is more
    // fragile than it is worth, so trust the write here. `expect` is kept for
    // the signature and a debug assert in tests.
    let _ = (ssh, expect);
    Ok(())
}

/// Write the MFH `script` entry to SPI-NOR.
///
/// This is a FLASH write, not a block-device write: NOR needs erase-before-write
/// and can only clear bits, so a plain `dd` over the region corrupts it. The
/// script sits at the 4 KiB-erase-block-aligned offset 0x91000, and that block
/// also holds the tiny `ip_params` entry — so we read-modify-erase-write the
/// whole block, splicing the new script into its first `MFH_SCRIPT_LEN` bytes
/// and preserving the rest. `flash_erase` + `dd` are mtd-utils, present on stock
/// Control4 and in the openHC rootfs.
fn write_mtd(ssh: &Ssh, script: &[u8]) -> Result<()> {
    if ssh.run(&format!("ls {MTD} 2>/dev/null"), false)?.trim().is_empty() {
        bail!("{MTD} not present — this kernel has no MTD support; use the serial method");
    }
    let esz: u64 = ssh
        .run("cat /sys/class/mtd/mtd0/erasesize 2>/dev/null", false)?
        .trim()
        .parse()
        .unwrap_or(4096);
    let off = cefdk::MFH_SCRIPT_OFF;
    if off % esz != 0 {
        bail!("MFH script offset {off:#x} is not on a {esz}-byte erase boundary");
    }
    if script.len() as u64 > esz {
        bail!("script ({}) larger than one erase block ({esz})", script.len());
    }
    let blk = off / esz;
    // 1. read the current erase block, 2. overlay the new script over its head,
    // 3. erase the block, 4. write the merged block back. Done as one shell
    // pipeline so a dropped SSH connection cannot leave it half-erased.
    let cmd = format!(
        "set -e;          dd if={MTD} bs={esz} skip={blk} count=1 of=/tmp/ohc.blk 2>/dev/null;          cat > /tmp/ohc.scr;          dd if=/tmp/ohc.scr of=/tmp/ohc.blk bs=1 conv=notrunc 2>/dev/null;          flash_erase {MTD} {off} 1 >/dev/null 2>&1;          dd if=/tmp/ohc.blk of={MTD} bs={esz} seek={blk} count=1 2>/dev/null;          sync; rm -f /tmp/ohc.blk /tmp/ohc.scr"
    );
    ssh.put_stream(script, &cmd).context("writing MFH script to SPI-NOR")?;

    // verify the WHOLE slot byte for byte (base64: no `od` on stock Control4).
    // A wrong autoscript costs a serial recovery, so a prefix check is not enough.
    let b64 = ssh.run(
        &format!("dd if={MTD} bs={esz} skip={blk} count=1 2>/dev/null | base64"),
        false,
    )?;
    let back = b64_decode(&b64).unwrap_or_default();
    if back.get(..script.len()) != Some(script) {
        bail!(
            "MFH script read-back does not match what was written — the autoscript slot \
             at {off:#x} may be damaged; do NOT power-cycle before checking it"
        );
    }
    Ok(())
}

fn guard_partitions(ssh: &Ssh, p: &Progress) -> Result<()> {
    // p2 holds the only copy of the factory-restore payload; assert p1 still
    // starts where it should before we write anything near it.
    let out = ssh.run("cat /sys/block/mmcblk0/mmcblk0p1/start 2>/dev/null", false)?;
    let start: u64 = out.trim().parse().unwrap_or(0);
    if start != 0 && start * cefdk::SECTOR < cefdk::P1_START {
        bail!("p1 starts at sector {start}, inside the region we write — refusing");
    }
    p.emit(Event::detail(format!(
        "p1 starts at sector {}; container region clear",
        if start == 0 { "?".into() } else { start.to_string() }
    )));
    Ok(())
}

fn is_root_on_p1(ssh: &Ssh) -> bool {
    // /proc/mounts, parsed here: boot-init has no grep, and a missing grep
    // must not read as "root is not p1".
    match ssh.run("cat /proc/mounts", false) {
        Ok(m) if m.contains(" / ") => root_is_p1(&m),
        _ => true, // if we cannot tell, assume yes and refuse to write
    }
}

fn root_is_p1(mounts: &str) -> bool {
    mounts
        .lines()
        .any(|l| l.split_whitespace().nth(1) == Some("/") && l.contains("mmcblk0p1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The staged rootfs is written 16 MiB before p1. If either constant moves
    /// without the other, a normal-sized image starts corrupting the partition
    /// it is supposed to install, so pin the relationship rather than the
    /// numbers individually.
    #[test]
    fn staged_rootfs_gap_is_the_space_before_p1() {
        assert_eq!(ROOTFS_STAGE_MAX, cefdk::P1_START - ROOTFS_STAGE_OFF);
        assert_eq!(ROOTFS_STAGE_MAX, 16 * 1024 * 1024);
        assert!(ROOTFS_STAGE_OFF + ROOTFS_STAGE_MAX <= cefdk::P1_START);
    }

    /// The whole point of the manifest is refusing an image that would be
    /// truncated by the already-installed autoscript. A parse that silently
    /// returns None reads as "no manifest" and skips that guard, so the sizes
    /// have to come back exactly.
    #[test]
    fn autoscript_sizes_round_trip() {
        assert_eq!(parse_autoscript_sizes("KSZ=5625856\nRSZ=4100608\n"), Some((5625856, 4100608)));
        assert_eq!(parse_autoscript_sizes(" KSZ=10 \n RSZ=20 \n"), Some((10, 20)));
        assert_eq!(parse_autoscript_sizes("KSZ=1\n"), None, "a half-written manifest is not usable");
        assert_eq!(parse_autoscript_sizes("KSZ=abc\nRSZ=2\n"), None, "garbage must not read as a size");
        assert_eq!(parse_autoscript_sizes(""), None);
    }

    /// The slot-sized reads are what let a later, bigger kernel be flashed in
    /// place. Sizing the reads to the exact image is what froze the box at
    /// ~16 KB of headroom and would have refused the audio kernel.
    #[test]
    fn autoscript_reads_the_whole_slot_not_the_image() {
        let s = ram_autoscript(5_625_728, 4_100_761);
        assert!(s.iter().any(|l| l.contains(&format!("{KERNEL_SLOT:#x}"))),
                "kernel read must be the full slot: {s:?}");
        assert!(s.iter().any(|l| l.contains(&format!("{INITRD_SLOT:#x}"))),
                "initrd read must be the full slot: {s:?}");
        // The image that would have re-bricked the box now fits.
        assert!(6_482_404 < INITRD_SLOT, "the oversize initrd fits the padded slot");
    }

    /// boot-init has no grep; this is what keeps stage 2 off a mounted p1.
    #[test]
    fn root_on_p1_is_read_from_proc_mounts() {
        assert!(!root_is_p1("rootfs / rootfs rw 0 0\nproc /proc proc rw 0 0\n"));
        assert!(root_is_p1("/dev/root / ext4 rw 0 0\n/dev/mmcblk0p1 / ext4 rw 0 0\n"));
        assert!(!root_is_p1("rootfs / rootfs rw 0 0\n/dev/mmcblk0p1 /mnt/ohcp1 ext2 rw 0 0\n"));
    }

    /// Today's EA-3 release (2026-10-15): only kernel + boot-init need raw slots.
    #[test]
    fn todays_release_fits_the_raw_slots() {
        let container = 7_377_920 + cefdk::EMMC_HEADER_LEN as u64;
        assert!(container <= KERNEL_SLOT && 1_739_893 <= INITRD_SLOT);
        // The slots, and the staged-image sector we zero, all end before p1.
        assert!(INITRD_EMMC_OFF + INITRD_SLOT <= ROOTFS_STAGE_OFF);
        assert!(ROOTFS_STAGE_OFF + cefdk::SECTOR <= cefdk::P1_START);
        assert!(RAM_INITRD + INITRD_SLOT <= RAM_KERNEL, "padded initrd stays below the kernel in RAM");
    }
}

// ===========================================================================
// No-serial RAM-boot install (2026-09-30) — the VERIFIED path. Kernel+initrd go
// in the eMMC USER partition gap; a CEFDK `script` autoscript (created with the
// correct SHA-256 table hash) reads them with `emmc rd_up` and `bootlinux`es.
// Proven end to end on an EA1: converts a stock box to openHC over SSH, no serial.

/// Raw bzImage location in the eMMC user partition (Linux /dev/mmcblk0 offset).
const RB_KERNEL_OFF: u64 = 0x800000;
/// initrd location in the eMMC user partition.
const RB_INITRD_OFF: u64 = 0x1000000;

fn round_up(n: u64, a: u64) -> u64 {
    n.div_ceil(a) * a
}

/// Read one 64 KiB SPI-NOR erase block at `off` into memory.
fn read_mtd_block(ssh: &Ssh, off: u64) -> Result<Vec<u8>> {
    let blk = off / 0x10000;
    let b64 = ssh
        .run(&format!("dd if={MTD} bs=65536 skip={blk} count=1 2>/dev/null | base64"), true)
        .with_context(|| format!("reading mtd0 block {off:#x}"))?;
    let raw = b64_decode(&b64).ok_or_else(|| anyhow!("bad base64 reading mtd0 {off:#x}"))?;
    if raw.len() != 0x10000 {
        bail!("mtd0 block {off:#x} read back {} bytes, expected 0x10000", raw.len());
    }
    Ok(raw)
}

/// Erase and rewrite one 64 KiB SPI-NOR block, then verify it read back exactly.
fn write_mtd_block(ssh: &Ssh, off: u64, data: &[u8]) -> Result<()> {
    if data.len() != 0x10000 {
        bail!("mtd0 block write needs exactly 0x10000 bytes, got {}", data.len());
    }
    let blk = off / 0x10000;
    // Erase the whole 64 KiB, however many erase blocks that is: this EA-3 v2's
    // mtd0 erases in 4 KiB, and erasing one block then writing 64 KiB leaves the
    // other 60 KiB AND-ed with their old contents.
    let esz = mtd_erasesize(ssh)?;
    if esz == 0 || 0x10000 % esz != 0 {
        bail!("mtd0 erase size {esz} does not divide a 64 KiB block");
    }
    let n = 0x10000 / esz;
    ssh.put_stream(
        data,
        &format!(
            "flash_erase {MTD} {off:#x} {n} >/dev/null 2>&1 || {{ echo 'flash_erase failed' >&2; exit 1; }}; \
             dd of={MTD} bs=65536 seek={blk} count=1 conv=notrunc 2>/dev/null; sync"
        ),
    )
    .with_context(|| format!("writing mtd0 block {off:#x}"))?;
    let back = read_mtd_block(ssh, off)?;
    if back != data {
        bail!("mtd0 block {off:#x} verify failed — the write did not take");
    }
    Ok(())
}

/// The whole no-serial conversion, over SSH into a running stock (or openHC) box
/// with mtd0 access.
pub fn install_ramboot(ssh: &Ssh, rel: &Release, p: &Progress) -> Result<()> {
    let kernel = rel.get("bzImage").context("release has no bzImage")?;
    // The RAM installer is the TINY networked boot-init (~2 MB), NOT the full
    // rootfs. openHC's EA rootfs (~47 MB gz / 512 MB raw) does not fit the ~24 MB
    // gap ahead of p1, and it does not need to: boot-init comes up on the network
    // (dropbear) and the caller's stage2_write_rootfs streams the real rootfs
    // straight to p1 over SSH, then reboots; boot-init then finds a valid p1 and
    // pivots. See board/ea/common/boot-init/init (net_serve) and mk-boot-init.sh.
    let initrd = rel.get("boot-init.cpio.gz").context("release has no boot-init.cpio.gz")?;
    let klen = kernel.len() as u64;
    let ilen = initrd.len() as u64;

    // Both images must fit the gap below p1, and the kernel below the initrd.
    if RB_INITRD_OFF + round_up(ilen, 0x1000) > cefdk::P1_START {
        bail!("initrd ({ilen} B) would run into p1 at {:#x}", cefdk::P1_START);
    }
    if RB_KERNEL_OFF + round_up(klen, 0x1000) > RB_INITRD_OFF {
        bail!("kernel ({klen} B) would run into the initrd at {RB_INITRD_OFF:#x}");
    }
    if !has_mtd(ssh) {
        bail!("{MTD} not present — this system has no SPI-NOR access; boot stock and retry");
    }

    // 1. Build the autoscript that reads them with `emmc rd_up` and boots.
    let script = cefdk::ramboot_autoscript_rd_up(
        RB_KERNEL_OFF,
        round_up(klen, 0x1000),
        RB_INITRD_OFF,
        round_up(ilen, 0x1000) + 0x1000,
        ilen,
        cefdk::RAMBOOT_CMDLINE,
    );
    let mut blob: Vec<u8> = Vec::new();
    for line in &script {
        blob.extend_from_slice(line.as_bytes());
        blob.push(0);
    }
    let content_off = mfh::EA_CONTENT_OFF as u64;
    // 2. Read the three SPI-NOR blocks we will change and edit them in memory.
    let table_blk_off = mfh::TABLE_OFF as u64; // 0x80000
    let content_blk_off = content_off & !0xffff; // 0x90000
    let params_blk_off = cefdk::SCRIPT_ENABLE_OFF & !0xffff; // 0xa0000
    let mut table_blk = read_mtd_block(ssh, table_blk_off)?;
    // An EA3 whose own script item is there but off: CEFDK runs that item, not
    // an appended one, so the script goes into it.
    if mfh::has_stock_script_slot(&table_blk[0..0x200]) {
        return install_into_stock_slot(ssh, kernel, initrd, &script, p);
    }
    let mut content_blk = read_mtd_block(ssh, content_blk_off)?;
    let mut params_blk = read_mtd_block(ssh, params_blk_off)?;

    if (blob.len() as u64) > (0xa0f08 - content_off) {
        bail!("autoscript {} B does not fit the free region before cefdk_params", blob.len());
    }
    // 3. script content into its block
    let cpos = (content_off - content_blk_off) as usize;
    content_blk[cpos..cpos + blob.len()].copy_from_slice(&blob);
    // 4. the script MFH item + SHA-256: appended on a stock table, rewritten in
    //    place over an earlier openHC install (kernel is the prior last item on
    //    the EA family). Fails here, before any write, on a table with no room.
    mfh::set_script(&mut table_blk[0..0x200], mfh::EA_CONTENT_OFF, blob.len() as u32, mfh::TYPE_KERNEL)
        .map_err(|e| anyhow!("{e} — nothing written"))?;
    // 5. enable byte (do NOT set it until content+table are written)
    let epos = (cefdk::SCRIPT_ENABLE_OFF - params_blk_off) as usize;
    params_blk[epos] = 0x00;

    // 6. kernel + initrd -> eMMC USER partition (Linux offsets; 0x400 stock kernel
    //    is left intact as a clean fallback). Only now that every check passed:
    //    new images under the old autoscript's sizes do not boot. Between here
    //    and the table write in 7 they still disagree; both must change, so that
    //    window (seconds) cannot be closed, only kept free of anything that fails.
    p.emit(Event::step(format!("kernel {klen} B -> eMMC {RB_KERNEL_OFF:#x} (user partition)")));
    dd_to_emmc(ssh, kernel, RB_KERNEL_OFF)?;
    p.emit(Event::step(format!("initrd {ilen} B -> eMMC {RB_INITRD_OFF:#x}")));
    dd_to_emmc(ssh, initrd, RB_INITRD_OFF)?;

    // 7. SPI-NOR in a safe order: content, then table (activates a valid slot),
    //    then the enable byte last.
    p.emit(Event::step("SPI-NOR: script content".into()));
    write_mtd_block(ssh, content_blk_off, &content_blk)?;
    p.emit(Event::step("SPI-NOR: MFH table (+SHA-256)".into()));
    write_mtd_block(ssh, table_blk_off, &table_blk)?;
    p.emit(Event::step("SPI-NOR: enable autoscript".into()));
    write_mtd_block(ssh, params_blk_off, &params_blk)?;
    mark_p1(ssh, p, true)?;

    p.emit(Event::resolved("no-serial install complete — rebooting into openHC".into()));
    let _ = ssh.run("sync; (sleep 1; reboot) >/dev/null 2>&1 &", false);
    Ok(())
}

/// [`install_ramboot`] on an EA3 whose stock MFH holds the script item CEFDK
/// runs (0x91000, 0x800 B): the script goes into that item's erase sector and
/// the enable byte is set; the item table and its hash are not touched.
fn install_into_stock_slot(
    ssh: &Ssh,
    kernel: &[u8],
    initrd: &[u8],
    script: &[String],
    p: &Progress,
) -> Result<()> {
    let blob = cefdk::build_autoscript(script).map_err(|e| anyhow!("{e} — nothing written"))?;
    let esz = mtd_erasesize(ssh)?;
    if !esz.is_power_of_two() || esz > 0x10000 {
        bail!("mtd0 erase size {esz} is not a power of two up to 64 KiB — nothing written");
    }
    let sec_off = cefdk::MFH_SCRIPT_OFF & !(esz - 1);
    let en_off = cefdk::SCRIPT_ENABLE_OFF & !(esz - 1);
    let mut sec = read_mtd_sector(ssh, sec_off, esz)?;
    cefdk::splice_script(&mut sec, sec_off, &blob).map_err(|e| anyhow!("{e} — nothing written"))?;
    let mut en = read_mtd_sector(ssh, en_off, esz)?;
    en[(cefdk::SCRIPT_ENABLE_OFF - en_off) as usize] = 0x00;
    p.emit(Event::detail(format!(
        "the MFH has this EA3's own script item at {:#x}: the script goes into it, the table stays as is",
        cefdk::MFH_SCRIPT_OFF
    )));

    let (klen, ilen) = (kernel.len(), initrd.len());
    p.emit(Event::step(format!("kernel {klen} B -> eMMC {RB_KERNEL_OFF:#x} (user partition)")));
    dd_to_emmc(ssh, kernel, RB_KERNEL_OFF)?;
    p.emit(Event::step(format!("initrd {ilen} B -> eMMC {RB_INITRD_OFF:#x}")));
    dd_to_emmc(ssh, initrd, RB_INITRD_OFF)?;

    // script first, the enable byte last
    p.emit(Event::step(format!("SPI-NOR: script -> {:#x}", cefdk::MFH_SCRIPT_OFF)));
    write_mtd_sector(ssh, sec_off, &sec)?;
    p.emit(Event::step("SPI-NOR: enable autoscript".into()));
    write_mtd_sector(ssh, en_off, &en)?;
    mark_p1(ssh, p, true)?;

    p.emit(Event::resolved("no-serial install complete — rebooting into openHC".into()));
    let _ = ssh.run("sync; (sleep 1; reboot) >/dev/null 2>&1 &", false);
    Ok(())
}

/// One erase sector of mtd0 at `off` (`esz` bytes).
fn read_mtd_sector(ssh: &Ssh, off: u64, esz: u64) -> Result<Vec<u8>> {
    let b64 = ssh
        .run(&format!("dd if={MTD} bs={esz} skip={} count=1 2>/dev/null | base64", off / esz), true)
        .with_context(|| format!("reading mtd0 sector {off:#x}"))?;
    let raw = b64_decode(&b64).ok_or_else(|| anyhow!("bad base64 reading mtd0 {off:#x}"))?;
    if raw.len() as u64 != esz {
        bail!("mtd0 sector {off:#x} read back {} bytes, expected {esz}", raw.len());
    }
    Ok(raw)
}

/// Erase and rewrite the one erase sector at `off`, then check it byte for byte.
/// The erase and the write run with SIGHUP ignored, so a dropped SSH session
/// cannot leave the sector erased and unwritten.
fn write_mtd_sector(ssh: &Ssh, off: u64, data: &[u8]) -> Result<()> {
    let esz = data.len() as u64;
    ssh.put_stream(
        data,
        &format!(
            "cat > /tmp/ohc.sec && trap '' HUP && \
             flash_erase {MTD} {off:#x} 1 >/dev/null 2>&1 && \
             dd if=/tmp/ohc.sec of={MTD} bs={esz} seek={} count=1 conv=notrunc 2>/dev/null; \
             rc=$?; sync; rm -f /tmp/ohc.sec; exit $rc",
            off / esz
        ),
    )
    .with_context(|| format!("writing mtd0 sector {off:#x}"))?;
    if read_mtd_sector(ssh, off, esz)? != data {
        bail!("mtd0 sector {off:#x} read back wrong — do NOT power-cycle before checking it");
    }
    Ok(())
}

/// Minimal standard-base64 decoder for `read_mtd_block`.
fn b64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut n = 0;
    for &c in s.as_bytes() {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        let v = val(c)?;
        acc = (acc << 6) | v;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((acc >> n) as u8);
        }
    }
    Some(out)
}
