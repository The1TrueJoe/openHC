//! Putting a downloaded image on THIS box — one installer per board.
//!
//! The same writes the flasher does over SSH, done locally. The HC-800 and the
//! HC-250 have one; the others check and download, and their install says to use
//! the flasher until theirs lands (each board stores its kernel differently:
//! the EAs in the MFH/eMMC, the CA-1 behind boot.scr, the IO Extender in NAND).
//! An HC-800 running openhc-debian installs openhc-debian's image instead
//! ([`hc800_debian`]); openhc-debian on the EAs uses the flasher.
use ohc_flash_core::hc250 as h250;
use ohc_flash_core::hc800 as hc;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where openhc-debian keeps the stock root partition its root file lives on.
pub const HOST: &str = "/mnt/ohc-host";
/// Room left on the stock root partition after the writes.
const MARGIN: u64 = 64 << 20;

pub fn supported(board: &str, debian: bool) -> bool {
    if debian {
        board == "hc800"
    } else {
        matches!(board, "hc800" | "hc250")
    }
}

pub fn install(board: &str, bundle: &Path) -> Result<(), String> {
    match board {
        "hc800" => hc800(bundle),
        "hc250" => hc250(bundle),
        other => Err(format!("no on-box installer for {other} yet — install this release with ohc-flash")),
    }
}

/// The first of `names` present in the bundle.
fn read_one(z: &mut zip::ZipArchive<File>, names: &[&str]) -> Result<Vec<u8>, String> {
    for n in names {
        if let Ok(mut f) = z.by_name(n) {
            let mut b = Vec::with_capacity(f.size() as usize);
            f.read_to_end(&mut b).map_err(|e| format!("read {n}: {e}"))?;
            return Ok(b);
        }
    }
    Err(format!("the bundle has none of {}", names.join(", ")))
}

/// A bzImage carries "HdrS" at 0x202 (the x86 boot protocol header).
pub fn looks_like_bzimage(b: &[u8]) -> bool {
    b.len() > 0x206 && &b[0x202..0x206] == b"HdrS"
}
pub fn looks_like_gzip(b: &[u8]) -> bool {
    b.len() > 2 && b[0] == 0x1f && b[1] == 0x8b
}
/// The HC-800's initramfs: gzip, or (with the ACPI tables cpio in front, as
/// openHC and openhc-debian build it) a cpio newc archive first.
pub fn looks_like_initramfs(b: &[u8]) -> bool {
    looks_like_gzip(b) || b.starts_with(b"070701") || b.starts_with(b"070702")
}

/// Write `data` beside `dst` and rename it over, so a power cut leaves either
/// file whole, then check the size.
fn replace(dst: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = dst.with_extension("new");
    let mut f = File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.write_all(data).and_then(|_| f.sync_all()).map_err(|e| format!("{}: {e}", tmp.display()))?;
    drop(f);
    std::fs::rename(&tmp, dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    let got = std::fs::metadata(dst).map(|m| m.len()).unwrap_or(0);
    if got != data.len() as u64 {
        return Err(format!("{}: wrote {got} bytes, expected {}", dst.display(), data.len()));
    }
    Ok(())
}

/// The HC-250 (SD install): replace `openhc.img` on the SD's OHCBOOT partition,
/// which U-Boot's bootohc loads, keeping the old one as `openhc.prev`. Nothing
/// else is touched, the NAND least of all. An image that fails twice gets its
/// third try from `openhc.prev`; after that the box lands on stock (the EEPROM
/// try count).
fn hc250(bundle: &Path) -> Result<(), String> {
    let mut z = zip::ZipArchive::new(File::open(bundle).map_err(|e| format!("{}: {e}", bundle.display()))?)
        .map_err(|e| format!("not a zip: {e}"))?;
    let img = read_one(&mut z, &[h250::IMAGE_FILE])?;
    h250::check_image(&img)?;
    drop(z);
    let mnt = PathBuf::from("/run/ohc/update/boot");
    std::fs::create_dir_all(&mnt).map_err(|e| e.to_string())?;
    let label = format!("LABEL={}", h250::BOOT_LABEL);
    let st = Command::new("mount").args(["-t", "vfat", &label]).arg(&mnt).status().map_err(|e| e.to_string())?;
    if !st.success() {
        return Err(format!("cannot mount {label}: is openHC installed on the SD?"));
    }
    let r = rotate(&mnt, &img);
    let _ = Command::new("sync").status();
    let _ = Command::new("umount").arg(&mnt).status();
    r
}

/// New image in as openhc.img, the running one kept as openhc.prev. Written
/// beside them first, so a cut leaves both old files whole.
fn rotate(dir: &Path, img: &[u8]) -> Result<(), String> {
    let cur = dir.join(h250::SD_IMAGE);
    let prev = dir.join(h250::SD_PREV);
    for f in [h250::SD_BAD, h250::SD_PREV] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    let tmp = cur.with_extension("new");
    let mut f = File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.write_all(img).and_then(|_| f.sync_all()).map_err(|e| format!("{}: {e}", tmp.display()))?;
    drop(f);
    if cur.exists() {
        std::fs::rename(&cur, &prev).map_err(|e| format!("{}: {e}", prev.display()))?;
    }
    std::fs::rename(&tmp, &cur).map_err(|e| format!("{}: {e}", cur.display()))
}

/// The HC-800: replace the kernel and initramfs on the kernel partition (sda3),
/// which is all the persistent install's GRUB entry boots. Nothing else on the
/// disk is touched — not the bootloader partition, not the factory restore
/// partition (sda2), not the MBR.
fn hc800(bundle: &Path) -> Result<(), String> {
    let mut z = zip::ZipArchive::new(File::open(bundle).map_err(|e| format!("{}: {e}", bundle.display()))?)
        .map_err(|e| format!("not a zip: {e}"))?;
    let kernel = read_one(&mut z, &["openhc-hc800-kernel.img", "bzImage"])?;
    let initrd = read_one(&mut z, &["openhc-initrd.gz", "rootfs.cpio.gz"])?;
    if !looks_like_initramfs(&initrd) {
        return Err("the bundle's initramfs is neither gzip nor cpio".into());
    }
    write_kernel_part(&kernel, &initrd)
}

/// The kernel and initramfs (openhc-debian: its loader) onto sda3. Each file is
/// written beside the old one and renamed over it, so a power cut leaves either
/// image whole.
fn write_kernel_part(kernel: &[u8], initrd: &[u8]) -> Result<(), String> {
    if !looks_like_bzimage(kernel) {
        return Err("the bundle's kernel is not a bzImage".into());
    }
    let mnt = PathBuf::from("/run/ohc/update/kernel");
    std::fs::create_dir_all(&mnt).map_err(|e| e.to_string())?;
    let st = Command::new("mount").arg(hc::KERNEL_PART).arg(&mnt).status().map_err(|e| e.to_string())?;
    if !st.success() {
        return Err(format!("cannot mount {}", hc::KERNEL_PART));
    }
    let r = (|| {
        for (file, data) in [(hc::KERNEL_FILE, kernel), (hc::INITRD_FILE, initrd)] {
            replace(&mnt.join(file.trim_start_matches('/')), data)?;
        }
        Ok(())
    })();
    let _ = Command::new("sync").status();
    let _ = Command::new("umount").arg(&mnt).status();
    r
}

/// The HC-800 running openhc-debian: its image, read straight off the download
/// (~450 MB, and the stock root partition rarely has twice that free). The
/// Debian root goes onto the stock root partition as `openhc-root.ext4.gz`,
/// which the loader unpacks over the old root at the next boot; then openHC's
/// kernel and the new loader onto sda3. The files and checks are the flasher's
/// (ohc-flash-core hc800); the running root file is never written.
pub fn hc800_debian<R: Read>(src: &mut R) -> Result<(), String> {
    if !is_mountpoint(HOST) {
        return Err(format!("{HOST} is not mounted: this box does not boot openhc-debian's loader"));
    }
    let host = Path::new(HOST);
    let gz = host.join(hc::ROOT_GZ.trim_start_matches('/'));
    let part = host.join(format!("{}.part", hc::ROOT_GZ.trim_start_matches('/')));
    let root = host.join(hc::ROOT_FILE.trim_start_matches('/'));
    // An earlier update's, not unpacked yet: this one replaces it.
    let _ = std::fs::remove_file(&part);
    let _ = std::fs::remove_file(&gz);
    let r = (|| {
        let (mut kernel, mut loader, mut got_root) = (None, None, false);
        while let Some(mut f) = zip::read::read_zipfile_from_stream(src).map_err(|e| format!("download: {e}"))? {
            let name = f.name().rsplit('/').next().unwrap_or_default().to_string();
            if name == hc::ROOT_IMAGE {
                let free = free_bytes(HOST)?;
                if free < f.size() + MARGIN {
                    return Err(format!(
                        "{}: {} MB free, the new root needs {} MB",
                        hc::VENDOR_ROOT_PART,
                        free >> 20,
                        (f.size() + MARGIN) >> 20
                    ));
                }
                let mut out = File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
                // Reading to the end checks the entry's CRC.
                let n = std::io::copy(&mut f, &mut out).map_err(|e| format!("{}: {e}", part.display()))?;
                out.sync_all().map_err(|e| format!("{}: {e}", part.display()))?;
                if n != f.size() {
                    return Err(format!("{}: wrote {n} bytes, expected {}", part.display(), f.size()));
                }
                got_root = true;
            } else if name == hc::LOADER_IMAGE {
                loader = Some(read_entry(&mut f)?);
            } else if kernel.is_none() && matches!(name.as_str(), "openhc-hc800-kernel.img" | "bzImage") {
                kernel = Some(read_entry(&mut f)?);
            }
        }
        let kernel = kernel.ok_or("the image has no kernel")?;
        let loader = loader.ok_or(format!("the image has no {}", hc::LOADER_IMAGE))?;
        if !got_root {
            return Err(format!("the image has no {}", hc::ROOT_IMAGE));
        }
        if !looks_like_initramfs(&loader) {
            return Err("the image's loader is neither gzip nor cpio".into());
        }
        // At the next boot the loader unpacks the .gz over the old root.
        let isize = gzip_isize_of(&part)?;
        let old = std::fs::metadata(&root).map(|m| m.len()).unwrap_or(0);
        let free = free_bytes(HOST)?;
        if free + old < isize + MARGIN {
            return Err(format!(
                "{}: the new root unpacks to {} MB, and only {} MB will be free",
                hc::VENDOR_ROOT_PART,
                isize >> 20,
                (free + old) >> 20
            ));
        }
        std::fs::rename(&part, &gz).map_err(|e| format!("{}: {e}", gz.display()))?;
        let _ = Command::new("sync").status();
        write_kernel_part(&kernel, &loader)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

fn read_entry(f: &mut zip::read::ZipFile) -> Result<Vec<u8>, String> {
    let mut b = Vec::with_capacity(f.size() as usize);
    f.read_to_end(&mut b).map_err(|e| format!("{}: {e}", f.name()))?;
    Ok(b)
}

/// A gzip file's unpacked size, from its trailer.
fn gzip_isize_of(p: &Path) -> Result<u64, String> {
    use std::io::{Seek, SeekFrom};
    let mut f = File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut head = [0u8; 2];
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    let mut t = [0u8; 4];
    f.seek(SeekFrom::End(-4)).and_then(|_| f.read_exact(&mut t)).map_err(|e| e.to_string())?;
    if head != [0x1f, 0x8b] {
        return Err("the image's root is not gzip".into());
    }
    Ok(u32::from_le_bytes(t) as u64)
}

fn is_mountpoint(dir: &str) -> bool {
    std::fs::read_to_string("/proc/mounts").is_ok_and(|m| m.lines().any(|l| l.split(' ').nth(1) == Some(dir)))
}

/// Free bytes on the filesystem holding `dir` (df: busybox and coreutils alike).
fn free_bytes(dir: &str) -> Result<u64, String> {
    let out = Command::new("df").args(["-Pk", dir]).output().map_err(|e| format!("df: {e}"))?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .nth(1)
        .and_then(|l| l.split_whitespace().nth(3))
        .and_then(|k| k.parse::<u64>().ok())
        .map(|k| k << 10)
        .ok_or_else(|| format!("df {dir}: no answer"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hc250_keeps_the_previous_image() {
        let d = std::env::temp_dir().join(format!("ohc-rotate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        rotate(&d, b"one").unwrap();
        assert!(!d.join(h250::SD_PREV).exists());
        std::fs::write(d.join(h250::SD_BAD), b"bad").unwrap();
        rotate(&d, b"two").unwrap();
        rotate(&d, b"three").unwrap();
        assert_eq!(std::fs::read(d.join(h250::SD_IMAGE)).unwrap(), b"three");
        assert_eq!(std::fs::read(d.join(h250::SD_PREV)).unwrap(), b"two");
        assert!(!d.join(h250::SD_BAD).exists() && !d.join("openhc.new").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn recognises_the_images() {
        let mut k = vec![0u8; 0x300];
        k[0x202..0x206].copy_from_slice(b"HdrS");
        assert!(looks_like_bzimage(&k));
        assert!(!looks_like_bzimage(&[0u8; 0x300]));
        assert!(looks_like_gzip(&[0x1f, 0x8b, 8]));
        assert!(!looks_like_gzip(b"PK"));
        assert!(looks_like_initramfs(b"070701000000") && looks_like_initramfs(&[0x1f, 0x8b, 8]));
        assert!(!looks_like_initramfs(b"PK\x03\x04"));
        assert!(supported("hc800", false) && supported("hc250", false) && !supported("ca1", false));
        assert!(supported("hc800", true) && !supported("ea3-v1", true) && !supported("hc250", true));
    }
}
