//! CEFDK facts: eMMC layout, the kernel container, and the MFH autoscript.
//!
//! Pure constants and byte-builders, no I/O. Every number here was measured on
//! hardware — the comments say how, because a wrong value writes to the wrong
//! place on someone's flash.

// ------------------------------------------------------------- eMMC layout
//
// Measured on a live EA3 (matching the EA1). CEFDK's boot log states the first
// two outright:
//   "Read Kernel Size Successfully from emmc address(0x00000200)!"
//   "Successfully read (7009216) bytes of kernel ... from emmc address(0x00000400)"
//
//   0x000       MBR                          (0x55aa at 0x1fe)
//   0x200       container size, BE u32       (stock: 0x006af3c0 = 7,009,216)
//   0x400       CEFDK container header, 0x580 bytes
//   0x980       bzImage                      ("HdrS" at +0x202)
//   0x2000000   p1 begins (sector 65536, 32 MiB)

/// BE u32 total container length lives here.
pub const EMMC_SIZE_OFF: u64 = 0x200;
/// Container header starts here.
pub const EMMC_CONTAINER_OFF: u64 = 0x400;
/// Header length; the bzImage follows it.
pub const EMMC_HEADER_LEN: usize = 0x580;
/// Where the bzImage lands inside the container region.
pub const EMMC_KERNEL_OFF: u64 = EMMC_CONTAINER_OFF + EMMC_HEADER_LEN as u64;
/// First partition. Never write below this blindly.
pub const P1_START: u64 = 0x2000000;

/// Linux `/dev/mmcblk0` and CEFDK `emmc` agree on the offsets above — that is
/// why the network install works. They do NOT agree deep in the raw gap
/// (0xc00000), where a Linux-dd'd image reads back as garbage through CEFDK's
/// `emmc rd`. Keep raw-gap writes on the CEFDK side; keep container writes on
/// the Linux side. Proven the hard way.
pub const GAP_OFF_DEFAULT: u64 = 0xc00000;

pub const SECTOR: u64 = 512;

pub fn round_to_sector(n: u64) -> u64 {
    n.div_ceil(SECTOR) * SECTOR
}

// ------------------------------------------------------ MFH / autoscript
//
// `mfh list spi_nor` on a live EA3:
//   script   00 YES  0x00091000  0x00000800
//
// and the payload at that offset is plain ASCII — reading it back word by word
// gives "emmc", " rd ", "0xc0", ..., "200\0", then the next command begins right
// after the NUL. So the stored script is a run of NUL-terminated command
// strings: no header, no length prefix.
//
// THIS IS WHAT MAKES A NO-SERIAL TAKEOVER POSSIBLE on a secure-boot part: the
// region is `mtd0` from Linux, so the autoscript is writable over SSH, and the
// autoscript runs `bootlinux`, which does not verify the image.

/// SPI-NOR offset of the MFH `script` entry.
pub const MFH_SCRIPT_OFF: u64 = 0x91000;
/// Size of that entry.
pub const MFH_SCRIPT_LEN: usize = 0x800;

// ---- MFH item table structure (recovered from an EA1 mtd0 dump, 2026-09-30) ----
//
// CAUTION: `MFH_SCRIPT_OFF` above is only valid on a box that ALREADY HAS a
// script slot (an EA3 that has had `script on` run once). A virgin EA1 does NOT:
// its 0x91000 holds a `splash` item, and it has no `script` item at all, so
// blindly writing the autoscript to 0x91000 there clobbers a live item and CEFDK
// never runs it. Creating the slot over SSH means adding a real MFH item of type
// `script`; the constants below are what that needs. The SAFE way to make the
// slot is still CEFDK's own `script on` at the manufacturing shell (firmware
// writes the MFH correctly) — the ID-button path — until an over-SSH creator is
// proven against a `script on` before/after diff. A wrong MFH write BRICKS: the
// factory button does not restore mtd0.
//
/// SPI-NOR offset of the primary MFH item table (header, then 32-byte items).
pub const MFH_TABLE_OFF: u64 = 0x80000;
/// Bytes per MFH item: `[flags u32, addr u32, len u32, 0, 0, 0, type u32, 0]`.
pub const MFH_ITEM_SIZE: usize = 32;
/// `flags` value marking an item valid; `0xffffffff` in `type` marks it deleted.
pub const MFH_FLAG_VALID: u32 = 0x8000_0000;
/// The `type` value for the autorun script item, i.e. what `script on` creates.
/// Recovered from CEFDK's own type-name enum in the `bootloader` region
/// (index 12 = "script"; cross-checked against bootloader=3, cefdk_s3=16,
/// cefdk_s2h=18 which match this unit's items). Verify against a live `script on`
/// diff before writing it.
pub const MFH_TYPE_SCRIPT: u32 = 12;

/// RAM address the kernel is staged at before `bootlinux`, and the two CEFDK
/// globals that say where the image is and that there is no ramdisk. Recovered
/// from the working takeover; not derivable from anything public.
pub const KERNEL_ADDR: u64 = 0x6000000;
/// RAM address the initramfs is staged at (the `tftp get`/`emmc rd` destination
/// for rootfs.cpio.gz). Well clear of the kernel at 0x6000000.
pub const RAMDISK_ADDR: u64 = 0x4000000;
/// Where the TFTP netboot stages the initramfs: ABOVE the kernel. The netboot
/// serves the full rootfs.cpio.gz, which outgrew the 32 MB between RAMDISK_ADDR
/// and KERNEL_ADDR (44 MB measured) and was overwriting the start of the kernel.
/// The eMMC autoscripts keep RAMDISK_ADDR: their initrd is the small boot-init,
/// and changing them would change what is already flashed on installed boxes.
pub const NETBOOT_RAMDISK_ADDR: u64 = 0x7000000;
/// Top of the RAM CEFDK leaves usable for staging (its `mmap`: 1-200 MB).
pub const STAGING_RAM_END: u64 = 0xc800000;

/// Can a netboot kernel + initrd be staged without overlapping each other or
/// running past usable RAM? Checked before anything is typed at the shell, so an
/// oversize image is a clear error rather than a box that silently never boots.
pub fn netboot_fits(kernel_len: u64, initrd_len: u64) -> Result<(), String> {
    if KERNEL_ADDR + kernel_len > NETBOOT_RAMDISK_ADDR {
        return Err(format!(
            "kernel {kernel_len} B at {KERNEL_ADDR:#x} would run into the initrd at \
             {NETBOOT_RAMDISK_ADDR:#x} (max {} B)",
            NETBOOT_RAMDISK_ADDR - KERNEL_ADDR
        ));
    }
    if NETBOOT_RAMDISK_ADDR + initrd_len > STAGING_RAM_END {
        return Err(format!(
            "initrd {initrd_len} B at {NETBOOT_RAMDISK_ADDR:#x} would run past usable RAM \
             at {STAGING_RAM_END:#x} (max {} B)",
            STAGING_RAM_END - NETBOOT_RAMDISK_ADDR
        ));
    }
    Ok(())
}
pub const G_KBASE: u64 = 0xc90a4; // ord4 <this> = KERNEL_ADDR
pub const G_RD_FLAG: u64 = 0x837560; // ord4 <this> = 0 -> no ramdisk, 1 -> ramdisk present
pub const G_RD_ADDR: u64 = 0x837564; // ord4 <this> = RAMDISK_ADDR (when G_RD_FLAG = 1)
pub const G_RD_SIZE: u64 = 0x837568; // ord4 <this> = initramfs length in bytes

pub const DEFAULT_CMDLINE: &str =
    "console=uart8250,io,0x3f8 pci=realloc,nocrs root=/dev/mmcblk0p1 rootwait rw";

/// Command line for a pure-RAM boot off an initramfs: no `root=`, the rootfs IS
/// the ramdisk. `routeirq` is carried because the EA's SoC UARTs need it, and
/// `nocrs` because CEFDK's E820 does not describe the PCI host-bridge windows.
/// The console names the UART, not a baud: the kernel's earlycon has already set
/// the divisor at the UART's real 14.7456 MHz clock, and `ttyS0,115200` would
/// redo it at the legacy port's assumed 1.8432 MHz.
pub const RAMBOOT_CMDLINE: &str =
    "console=uart8250,io,0x3f8 pci=realloc,nocrs,routeirq rw";

/// The five commands that boot our kernel from raw eMMC.
///
/// `cache flush` is not optional: CEFDK's `emmc rd` DMAs into RAM without
/// invalidating the CPU cache, so without it bootlinux parses stale memory and
/// dies. That one line cost a full debugging session.
pub fn autoscript_for(kernel_off: u64, kernel_len: u64, cmdline: &str) -> Vec<String> {
    let size = round_to_sector(kernel_len);
    vec![
        format!("emmc rd {kernel_off:#x} {KERNEL_ADDR:#x} {size:#x}"),
        "cache flush".into(),
        format!("ord4 {G_KBASE:#x} = {KERNEL_ADDR:#x}"),
        format!("ord4 {G_RD_FLAG:#x} = 0x0"),
        format!("bootlinux \"{cmdline}\""),
    ]
}

/// The CEFDK shell commands that netboot openHC into RAM: pull the kernel and
/// initramfs over TFTP, then boot the initramfs directly (no `root=`).
///
/// This is the sibling of [`autoscript_for`] for the bring-up loop: same RAM
/// staging and same `ord4` globals, but the images come from the network at the
/// unlocked manufacturing shell instead of from eMMC, and there is a ramdisk, so
/// `G_RD_FLAG` is 1 and `G_RD_ADDR`/`G_RD_SIZE` describe it. The size is the
/// exact initramfs byte count: bootlinux hands it to the kernel as the ramdisk
/// length, and the kernel's gzip/cpio reader needs the whole image (unlike a
/// bzImage, it has no self-describing end the loader can find).
///
/// `box_ip` is the address CEFDK should take for the transfer (the BOOTP offer);
/// the mask/gateway match the point-to-point bring-up link. `cache flush` is as
/// mandatory here as in [`autoscript_for`] — the TFTP load DMAs into RAM without
/// invalidating the CPU cache.
pub fn ramboot_tftp_for(
    server_ip: &str,
    box_ip: &str,
    kernel_name: &str,
    initrd_name: &str,
    initrd_len: u64,
    cmdline: &str,
) -> Vec<String> {
    vec![
        format!("ip set {box_ip} 255.255.255.0 0.0.0.0"),
        format!("tftp get {server_ip} {KERNEL_ADDR:#x} {kernel_name}"),
        format!("tftp get {server_ip} {NETBOOT_RAMDISK_ADDR:#x} {initrd_name}"),
        "cache flush".into(),
        format!("ord4 {G_KBASE:#x} = {KERNEL_ADDR:#x}"),
        format!("ord4 {G_RD_FLAG:#x} = 0x1"),
        format!("ord4 {G_RD_ADDR:#x} = {NETBOOT_RAMDISK_ADDR:#x}"),
        format!("ord4 {G_RD_SIZE:#x} = {initrd_len:#x}"),
        format!("bootlinux \"{cmdline}\""),
    ]
}

#[cfg(test)]
mod netboot_layout_tests {
    use super::*;

    #[test]
    fn todays_ea3_release_fits_the_netboot_layout() {
        // ea3-v2 build of 2026-10-15: 7 377 920 B kernel, 44 325 507 B rootfs.
        assert!(netboot_fits(7_377_920, 44_325_507).is_ok());
    }

    #[test]
    fn oversize_images_are_refused() {
        assert!(netboot_fits(NETBOOT_RAMDISK_ADDR - KERNEL_ADDR + 1, 1).is_err());
        assert!(netboot_fits(1, STAGING_RAM_END - NETBOOT_RAMDISK_ADDR + 1).is_err());
    }

    #[test]
    fn initrd_is_staged_above_the_kernel() {
        let cmds = ramboot_tftp_for("10.0.0.1", "10.0.0.200", "bzImage", "rootfs.cpio.gz", 5, "x");
        assert!(cmds.contains(&format!("tftp get 10.0.0.1 {NETBOOT_RAMDISK_ADDR:#x} rootfs.cpio.gz")));
        assert!(cmds.contains(&format!("ord4 {G_RD_ADDR:#x} = {NETBOOT_RAMDISK_ADDR:#x}")));
        assert!(NETBOOT_RAMDISK_ADDR > KERNEL_ADDR);
    }
}

/// Pack shell commands into the MFH `script` payload: NUL-terminated strings
/// back to back, a final NUL to end the list, then 0xff padding (erased-flash
/// value, so a shorter re-write does not disturb what follows).
pub fn build_autoscript(lines: &[String]) -> Result<Vec<u8>, String> {
    let mut blob = Vec::new();
    for l in lines {
        let l = l.trim();
        if l.is_empty() {
            continue;
        }
        blob.extend_from_slice(l.as_bytes());
        blob.push(0);
    }
    blob.push(0);
    if blob.len() > MFH_SCRIPT_LEN {
        return Err(format!(
            "autoscript is {} bytes, MFH script entry holds {MFH_SCRIPT_LEN}",
            blob.len()
        ));
    }
    blob.resize(MFH_SCRIPT_LEN, 0xff);
    Ok(blob)
}

/// Put `script` (a [`build_autoscript`] blob) into the erase sector `sector`
/// read from SPI-NOR at `sector_off`, over the stock script item at
/// [`MFH_SCRIPT_OFF`]. Every byte outside that item stays as it was.
pub fn splice_script(sector: &mut [u8], sector_off: u64, script: &[u8]) -> Result<(), String> {
    if script.len() != MFH_SCRIPT_LEN {
        return Err(format!("script is {} bytes, the item is {MFH_SCRIPT_LEN}", script.len()));
    }
    let end = sector_off + sector.len() as u64;
    if MFH_SCRIPT_OFF < sector_off || MFH_SCRIPT_OFF + MFH_SCRIPT_LEN as u64 > end {
        return Err(format!(
            "script item {MFH_SCRIPT_OFF:#x} is not inside the sector {sector_off:#x}..{end:#x}"
        ));
    }
    let at = (MFH_SCRIPT_OFF - sector_off) as usize;
    sector[at..at + MFH_SCRIPT_LEN].copy_from_slice(script);
    Ok(())
}

/// Inverse of [`build_autoscript`], for showing what a unit currently has.
pub fn parse_autoscript(blob: &[u8]) -> Vec<String> {
    let mut out = vec![];
    for chunk in blob.split(|&b| b == 0) {
        let chunk: Vec<u8> = chunk.iter().copied().filter(|&b| b != 0xff).collect();
        if chunk.is_empty() {
            break;
        }
        out.push(String::from_utf8_lossy(&chunk).into_owned());
    }
    out
}

// ---------------------------------------------------------------------------
// No-serial autoscript (2026-09-30): the VERIFIED recipe that boots openHC from
// the eMMC gap with no serial. Two corrections over the older RAM-installer:
//   1. read with `emmc rd_up` (eMMC USER partition = Linux /dev/mmcblk0 offsets),
//      NOT `emmc rd` (Boot+User, offset shifted by the 2 MB boot partitions).
//   2. the kernel is a RAW bzImage in the gap, so linuxKernelBase points at it
//      directly (no +0x580 container header).
// See `mfh::append_script` for the item creation, and SCRIPT_ENABLE_OFF below.

/// Byte offset in SPI-NOR of the autoscript enable flag, inside `cefdk_params`
/// (item at 0xa0f08, +0x14). 0x00 = autoscript runs (`script on`); 0x01 = off.
pub const SCRIPT_ENABLE_OFF: u64 = 0xa0f1c;

/// The autoscript that RAM-boots openHC from the eMMC USER-partition gap. Reads
/// the raw bzImage and the initramfs, then `bootlinux`. Offsets are Linux
/// `/dev/mmcblk0` byte offsets (what `emmc rd_up` uses). `initrd_len` MUST be the
/// exact byte count (a cpio.gz does not self-describe its end).
pub fn ramboot_autoscript_rd_up(
    kernel_off: u64,
    kernel_read: u64,
    initrd_off: u64,
    initrd_read: u64,
    initrd_len: u64,
    cmdline: &str,
) -> Vec<String> {
    vec![
        format!("emmc rd_up {kernel_off:#x} {KERNEL_ADDR:#x} {kernel_read:#x}"),
        format!("emmc rd_up {initrd_off:#x} {RAMDISK_ADDR:#x} {initrd_read:#x}"),
        "cache flush".into(),
        format!("ord4 {G_KBASE:#x} = {KERNEL_ADDR:#x}"),
        format!("ord4 {G_RD_FLAG:#x} = 0x1"),
        format!("ord4 {G_RD_ADDR:#x} = {RAMDISK_ADDR:#x}"),
        format!("ord4 {G_RD_SIZE:#x} = {initrd_len:#x}"),
        format!("bootlinux \"{cmdline}\""),
    ]
}

#[cfg(test)]
mod splice_tests {
    use super::*;

    #[test]
    fn splice_only_touches_the_script_item() {
        // a 4 KiB erase sector at 0x91000 (ea3v2): the script item, then ip_params at 0x91800
        let mut sec: Vec<u8> = (0..0x1000u32).map(|i| (i * 7) as u8).collect();
        let before = sec.clone();
        let script = build_autoscript(&["emmc rd_up 0x800000 0x6000000 0x657000".into()]).unwrap();
        splice_script(&mut sec, MFH_SCRIPT_OFF, &script).unwrap();
        assert_eq!(&sec[..MFH_SCRIPT_LEN], &script[..]);
        assert_eq!(&sec[MFH_SCRIPT_LEN..], &before[MFH_SCRIPT_LEN..]);
        assert_eq!(parse_autoscript(&sec[..MFH_SCRIPT_LEN]), vec!["emmc rd_up 0x800000 0x6000000 0x657000"]);
    }

    #[test]
    fn splice_refuses_a_sector_without_the_item() {
        let script = build_autoscript(&["x".into()]).unwrap();
        assert!(splice_script(&mut vec![0; 0x1000], MFH_SCRIPT_OFF + 0x1000, &script).is_err());
        assert!(splice_script(&mut vec![0; 0x400], MFH_SCRIPT_OFF, &script).is_err());
        assert!(splice_script(&mut vec![0; 0x1000], MFH_SCRIPT_OFF, &script[..0x10]).is_err());
    }
}
