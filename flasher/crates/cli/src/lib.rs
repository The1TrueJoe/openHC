//! Thin CLI over the flasher crates. The same engine the GUI drives — this is
//! for power users and scripts. A library so the app's own binary can run it:
//! `ohc-flasher <command>` (or an `ohc-flash` link to it) is this CLI.

use ohc_flash_core::{board, cefdk, image, method, Method};
use ohc_flash_engine::{ca1, control4, ea, hc250, hc800, iox, netboot, network, Install, Progress, Release, Zigbee};
use ohc_flash_transport as tp;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Run one command; `args` excludes the program name.
pub fn run(args: Vec<String>) -> ExitCode {
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let rest = &args[args.len().min(1)..];
    let ok = match cmd {
        "boards" => { boards(); true }
        "discover" => discover(rest),
        "identify" => identify(rest),
        "plan" => plan(rest),
        "validate" => validate(rest),
        "install" => install(rest),
        "control4" => control4_cmd(rest),
        "rootfs" => rootfs(rest),
        // Two boards, two netboot wire protocols. The EA drives CEFDK's serial
        // console and answers a bare BOOTP cookie (--serial); the IO-Extender has
        // no console and speaks full DHCP+TFTP (--mac/--image). Pick by the flag
        // that only one of them takes.
        "netboot" => {
            if rest.iter().any(|a| a == "--serial") { netboot_cmd(rest) } else { netboot_dhcp(rest) }
        }
        "boot" => boot(rest),
        "sh" => shell(rest),
        "push" => push(rest),
        "log" => log(rest),
        "reset" => reset(rest),
        "kexec" => kexec(rest),
        "uninstall" => uninstall(rest),
        "restore" | "factory-restore" => restore(rest),
        "wrap" => wrap(rest),
        "help" | "-h" | "--help" => { help(); true }
        other => { eprintln!("unknown command '{other}'\n"); help(); false }
    };
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn help() {
    println!(
        "openHC flasher (CLI)\n\n\
         usage: ohc-flash <command>\n\n\
           discover [--all]         find Control4 controllers on the network.\n\
                                    --all also lists the non-Control4 devices\n\
                                    announcing on the SDDP bus (TVs, amps, DVRs)\n\
           identify [HOST]          say what a unit is (auto-discovers if omitted)\n\
             \n\
           Any command taking [HOST] also accepts --password <pw> for a controller\n\
           whose root password is not the factory default.\n\
           boards                   list known boards\n\
           plan <board>            show what installing on <board> would do\n\
           validate <dir|zip> [board]\n\
                                    check a release's images; the board picks the\n\
                                    rules (an HC-800 release has no rootfs.ext2)\n\
           install [HOST] [--with W] [--zigbee Z] [--images <dir|zip>] [--dry-run] [--yes] [--method M]\n\
                                    install openHC. --with picks what goes on the box:\n\
                                    openhc (default), control4 (a Control4 controller\n\
                                    again), home-assistant or music-assistant (EA, HC-800:\n\
                                    openhc-debian, then the add-on over SSH).\n\
                                    The image is downloaded unless --images names one.\n\
                                    --zigbee control4 (EA, with control4) makes the radio\n\
                                    a Control4 Zigbee access point instead of openHC's.\n\
                                    EA: writes the kernel and initramfs,\n\
                                    reboots into RAM, then writes p1 and reboots into it\n\
                                    (--no-wait stops after stage 1; --self-install uses\n\
                                    the tiny boot-init instead).\n\
                                    HC-800: --method grub (default) installs it to the\n\
                                    kernel partition as the GRUB default, so it survives\n\
                                    a power cut; --boot-once makes that install hand the\n\
                                    default back to Control4 as openHC starts (safer for\n\
                                    a box you cannot reach); --method kexec writes\n\
                                    NOTHING and runs openHC from RAM.\n\
                                    IO Extender: --method nand writes the half of the\n\
                                    NAND stock never uses, from stock or openHC; three\n\
                                    failed openHC boots fall back to stock on their own.\n\
                                    HC-250: --method sd (default) puts openHC on the\n\
                                    interior SD card, booted by stock U-Boot (stock ->\n\
                                    RAM openHC -> stock -> openHC from the SD, about\n\
                                    5 min); --method kexec runs it from RAM, writing\n\
                                    nothing. `boot` and `uninstall` take --images too.\n\
                                    --netconsole <ip>[:port] ships the boot log to you\n\
                                    --with control4 waits for openHC, installs\n\
                                    openhc-control4, and saves the Composer driver to your\n\
                                    Downloads (--control4 is the same)\n\
           control4 [HOST] [--zigbee Z]  the same, on a box already running openHC\n\
           rootfs [HOST] --images <dir|zip> [--yes]\n\
                                    stage 2: write rootfs to p1 (box must be RAM-booted)\n\
           netboot --serial <dev> --mac <aa:bb:..> [--images <dir|zip>]\n\
                   [--server-ip <ip>] [--box-ip <ip>] [--cmdline <str>] [--no-wait]\n\
                   [--broadcast <ip>]  BOOTP reply address (default: server's /24\n\
                                    broadcast; 255.255.255.255 for a link-local link)\n\
                   [--shell-only]   stop at the CEFDK shell (no ramboot) and free\n\
                                    the serial for hand-driven MFH/script work\n\
                                    EA bring-up: netboot openHC into RAM from CEFDK's\n\
                                    manufacturing shell — answers BOOTP with the C4 cookie,\n\
                                    serves the images over TFTP, and drives the serial\n\
                                    console. Writes NOTHING to the box. Needs sudo (binds\n\
                                    :67/:69) and the ID button held through a power cycle.\n\
           sh <host> <command>      run a command on a unit\n\
           push <host> <file>...    copy files into /tmp on a unit\n\
           log [--port N]           listen for netconsole (run this BEFORE an install\n\
                                    that passes --netconsole; the boot log cannot be\n\
                                    recovered afterwards)\n\
           reset [HOST]             sysrq-reboot, through the kernel rather than init\n\
           kexec [HOST] --images <dir> [--cmdline <str>]\n\
                                    boot a kernel (+ rootfs.cpio.gz, if present) in RAM\n\
                                    from a running openHC, no ID button. Writes nothing\n\
                                    to flash; the next reboot is back to the installed\n\
                                    openHC. The kexec'd kernel inherits hardware state.\n\
           boot [HOST]              re-enter an INSTALLED openHC (HC-800: after any reset;\n\
                                    IO Extender: after a fallback to stock)\n\
           uninstall [HOST] [--yes]  boot stock again. HC-800: restore the stock menu.lst;\n\
                                    IO Extender: U-Boot boots stock (openHC stays, for boot)\n\
           restore [HOST] [--yes]    back to factory, on any board (alias factory-restore).\n\
                                    IO Extender: U-Boot's default boot, slot erased. HC-800\n\
                                    and CA-1: Control4's own recovery re-images the box.\n\
                                    EA: removes openHC's autoscript, then Control4's recovery\n\
           wrap <bzImage> <out> [--header FILE]\n\
                                    wrap a bzImage in a CEFDK container\n\
           netboot --mac <MAC> --image <FILE> [--board NAME]\n\
                   [--client-ip A] [--server-ip A] [--bootfile NAME] [--minutes N]\n\
                                    answer ONE box's DHCP and TFTP it a kernel, for a\n\
                                    unit whose console is unreachable.\n\
                                    --board supplies the addresses a bootloader has\n\
                                    hardcoded (ioxv1: serverip 192.168.0.10).\n\n\
         The GUI (`ohc-flasher`) is the primary front end for non-CLI users.\n"
    );
}

fn boards() {
    for b in board::BOARDS {
        let flags: Vec<&str> = [("switch", b.has_switch), ("wifi", b.has_wifi), ("secure-boot", b.secure_boot)]
            .iter().filter(|(_, on)| *on).map(|(f, _)| *f).collect();
        let flags = if flags.is_empty() { "-".into() } else { flags.join(",") };
        println!("  {:<12} {:<40} {}", b.name, b.desc, flags);
    }
}

fn discover(rest: &[String]) -> bool {
    println!("scanning...");
    // The Control4-only rule lives in the transport, so this and the GUI cannot
    // disagree about what counts as a controller.
    let all = rest.iter().any(|a| a == "--all");
    let found = if all { tp::discover_all(true) } else { tp::discover(true) };
    if found.is_empty() {
        println!("  nothing found. A freshly restored unit may not answer ICMP yet; \
                  try again, pass the IP directly, or use --all to see every device \
                  on the SDDP bus.");
        return false;
    }
    // Columns sized to the data, so a fleet with long names does not wrap and a
    // fleet without any does not leave a gutter.
    let w = |pick: fn(&tp::Found) -> String| {
        found.iter().map(|f| pick(f).chars().count()).max().unwrap_or(0)
    };
    let wn = w(|f| f.name.clone().unwrap_or_default()).max(4);
    let wm = w(|f| f.model.clone().unwrap_or_default()).max(5);

    println!(
        "  {:<16} {:<17} {:<wn$} {:<wm$} {}",
        "ADDRESS", "MAC", "NAME", "MODEL", "VIA"
    );
    for f in &found {
        // A controller is what you can install onto; everything else on the
        // SDDP bus is a device Control4 drives. Marking it saves the operator
        // working it out from the type string.
        let lead = if f.is_director { "*" } else { " " };
        println!(
            "{lead} {:<16} {:<17} {:<wn$} {:<wm$} {}",
            f.ip,
            f.mac.clone().unwrap_or_else(|| "-".into()),
            f.name.clone().unwrap_or_else(|| "-".into()),
            f.model.clone().unwrap_or_else(|| "-".into()),
            f.via.join(","),
        );
    }
    if found.iter().any(|f| f.is_director) {
        println!("\n  * = answered as a Control4 controller");
    }
    if found.iter().any(|f| f.name.is_none()) {
        // Say why a row is bare rather than leaving it looking like a failure.
        for line in [
            "Rows with no name were found by MAC alone. SDDP announcements are periodic —",
            "one unit here advertises max-age 5000, about 80 minutes — and a controller with",
            "Director disabled never announces at all. `identify <ip>` asks the unit directly.",
        ] {
            println!("  {line}");
        }
    }
    true
}

fn auto_host() -> Option<String> {
    let found = tp::discover(true);
    match found.len() {
        1 => { println!("  using {}", found[0].ip); Some(found[0].ip.clone()) }
        0 => { println!("  no units found; pass the IP explicitly"); None }
        _ => {
            println!("  multiple units found; pass one explicitly:");
            for f in &found { println!("    {}", f.ip); }
            None
        }
    }
}

fn connect(rest: &[String]) -> Option<(String, tp::Ssh)> {
    let host = rest.iter().find(|a| !a.starts_with("--")).cloned().or_else(auto_host)?;
    // --password handles a calculated or dealer-set root password; the known
    // factory and openHC logins are tried after it.
    let pw = rest.windows(2).find(|w| w[0] == "--password").map(|w| w[1].clone());
    let extra: Vec<String> = pw.into_iter().collect();
    match tp::first_working_login_with(&host, &extra) {
        Some(s) => Some((host, s)),
        None if tp::ssh_port_open(&host) => {
            // NOT "no password worked". On OS 3.1.0 and later there IS no root
            // password — Control4 removed it — so trying more of them is not the
            // answer and saying "wrong password" sends people looking for one
            // that does not exist. Measured both ways: the factory password
            // still works on an HC-800 running the 2.x image, and an EA-3 on
            // 3.3.3 refuses it.
            eprintln!("  {host} answers on 22 but refused every login this tool knows.");
            eprintln!("    On Control4 OS 3.1.0 and later there is no default root password at");
            eprintln!("    all — it was removed, so no amount of guessing will work. Add an SSH");
            eprintln!("    user with Composer's Network Tools, then pass --password <pw>, or");
            eprintln!("    install a key and let this fall through to key auth.");
            eprintln!("    On OS 3.0.x and earlier, root / t0talc0ntr0l4! is the factory login.");
            None
        }
        None => { eprintln!("  cannot reach {host} over SSH"); None }
    }
}

fn identify(rest: &[String]) -> bool {
    let Some((host, ssh)) = connect(rest) else { return false };
    let id = tp::identify(&ssh);
    println!("  {host}: {}", id.describe());
    if let Some(v) = &id.version {
        println!("    running version {v}");
    }
    for (k, v) in &id.raw { println!("    {k}: {}", v.trim()); }
    report_unknown(&id);
    id.board.is_some()
}

/// This flasher's version: CI bakes in `OHC_VERSION`, a local build says so.
const VERSION: &str = match option_env!("OHC_VERSION") {
    Some(v) => v,
    None => concat!(env!("CARGO_PKG_VERSION"), "-local"),
};

/// A board the table doesn't know: say so, and offer a prefilled issue.
fn report_unknown(id: &ohc_flash_core::Identity) {
    let Some(u) = &id.unknown else { return };
    let model = id.raw.iter().find(|(k, _)| k == "name").map(|(_, v)| v.trim());
    println!("  unknown board: {} is not in the flasher's table yet.", u.describe());
    println!("  To get it added, open this prefilled GitHub issue (nothing is sent unless you submit it):");
    println!("    {}", board::unknown_board_issue_url(u, model, VERSION));
}

fn plan(rest: &[String]) -> bool {
    let Some(name) = rest.first() else {
        eprintln!("usage: ohc-flash plan <board> [method]"); return false
    };
    let Some(b) = board::by_name(name) else { eprintln!("unknown board '{name}'"); return false };
    let id = ohc_flash_core::Identity { board: Some(b), candidates: vec![b], running: board::Running::Stock,
            version: None, raw: vec![], warning: None, unknown: None };
    println!("  board:  {} ({})", b.name, b.desc);

    // Named method: show just that one. Otherwise show the preferred method and
    // then EVERY other method that also applies — on the HC-800 the choice
    // between writing nothing and writing the bootloader is the whole decision,
    // and hiding the second option behind a flag nobody knows about is not a
    // way to present it.
    if let Some(want) = rest.get(1) {
        let Some(&m) = method::METHODS.iter().find(|m| m.name() == want.as_str()) else {
            eprintln!("unknown method '{want}'"); return false
        };
        if let Err(why) = m.suitable(&id) { eprintln!("  {} does not apply: {why}", m.name()); return false }
        show_plan(b, m, true);
        return true;
    }
    let (Some(m), rej) = method::choose(&id, None) else { eprintln!("no method for {}", b.name); return false };
    show_plan(b, m, true);
    for other in method::METHODS.iter().copied().filter(|&o| o != m && o.suitable(&id).is_ok()) {
        println!("\n  also available:");
        show_plan(b, other, false);
    }
    for (rm, why) in rej { println!("  (not {}: {why})", rm.name()); }
    true
}

fn show_plan(b: &board::Board, m: Method, steps: bool) {
    println!("  method: {} — {}", m.name(), m.summary());
    let pl = method::plan(b, m);
    if steps {
        for s in &pl.steps { println!("    - {s}"); }
    }
    for w in &pl.writes { println!("    ! {w}"); }
    println!("  recovery: {}", pl.reversible);
}

fn images_arg(rest: &[String]) -> PathBuf {
    rest.windows(2).find(|w| w[0] == "--images").map(|w| PathBuf::from(&w[1]))
        .unwrap_or_else(|| PathBuf::from("output/images"))
}

/// `validate <dir|zip> [board]`.
///
/// The board matters: an HC-800 release legitimately has no `rootfs.ext2` and
/// no size ceiling, so running the EA checks over it reports a missing file
/// that was never supposed to be there. Defaults to the EA rules, which is what
/// every caller before this meant.
fn validate(rest: &[String]) -> bool {
    let args: Vec<&String> = rest.iter().filter(|a| !a.starts_with("--")).collect();
    let path = args.first().map(|s| PathBuf::from(s.as_str())).unwrap_or_else(|| images_arg(rest));
    let family = args.get(1).and_then(|n| board::by_name(n)).map(|b| b.family);
    match Release::open(&path) {
        Ok(rel) => {
            let kern = rel.get("openhc-hc800-kernel.img").or_else(|| rel.get("bzImage"));
            let head = kern.map(|b| b[..b.len().min(0x400)].to_vec());
            let klen = kern.map(|b| b.len() as u64).unwrap_or(0);
            if family == Some(board::Family::Omap) {
                let kit = ["ohc_kexec.ko", "ohc-kexec.sh", "ohc-boot-env.sh"];
                let mut probs: Vec<String> = match rel.get(ohc_flash_core::hc250::IMAGE_FILE) {
                    Some(img) => ohc_flash_core::hc250::check_image(img).err().into_iter().collect(),
                    None => vec![format!("no {}", ohc_flash_core::hc250::IMAGE_FILE)],
                };
                probs.extend(kit.iter().filter(|k| !rel.has(k)).map(|k| format!("no {k} (stock-side kit)")));
                for p in &probs { println!("  ! {p}"); }
                if probs.is_empty() { println!("  ok: {} — HC-250 image and stock-side kit", rel.source); }
                return probs.is_empty();
            }
            let (probs, note) = match family {
                Some(board::Family::Hc) => {
                    let initrd = rel.has("rootfs.cpio.gz")
                        || rel.has("openhc-initrd.gz")
                        || (rel.has(ohc_flash_core::hc800::LOADER_IMAGE) && rel.has(ohc_flash_core::hc800::ROOT_IMAGE));
                    (
                        image::hc_problems(head.as_deref(), klen, initrd),
                        "initramfs present, no size ceiling on this board".to_string(),
                    )
                }
                _ => (
                    image::ea_problems(head.as_deref(), klen, rel.has("rootfs.ext2"), true),
                    format!("{} B headroom, rootfs present", image::headroom(klen)),
                ),
            };
            if probs.is_empty() {
                println!("  ok: {} — kernel {klen} B ({note})", rel.source);
                true
            } else {
                for p in probs { println!("  ! {p}"); }
                false
            }
        }
        Err(e) => { eprintln!("  {e}"); false }
    }
}

/// Wrap a bzImage in a CEFDK container.
///
/// This exists so the Buildroot post-image step and the installer agree on the
/// container layout by construction rather than by two implementations staying
/// in sync. board/ea/common/post-image.sh calls it.
fn wrap(rest: &[String]) -> bool {
    let args: Vec<&String> = rest.iter().filter(|a| !a.starts_with("--")).collect();
    if args.len() < 2 {
        eprintln!("usage: ohc-flash wrap <bzImage> <out> [--header FILE]");
        return false;
    }
    let (src, dst) = (Path::new(args[0]), Path::new(args[1]));

    let header = match rest.iter().position(|a| a == "--header") {
        Some(i) => match rest.get(i + 1) {
            Some(h) => match std::fs::read(h) {
                Ok(b) => Some(b),
                Err(e) => { eprintln!("wrap: {h}: {e}"); return false; }
            },
            None => { eprintln!("wrap: --header needs a path"); return false; }
        },
        None => None,
    };

    let kernel = match std::fs::read(src) {
        Ok(b) => b,
        Err(e) => { eprintln!("wrap: {}: {e}", src.display()); return false; }
    };

    // Catch a non-kernel here rather than on hardware: a container built from
    // the wrong file boots to nothing and looks like a driver problem.
    if !image::is_bzimage(&kernel) {
        eprintln!("wrap: {} is not a bzImage (no 0x55aa/HdrS magic)", src.display());
        return false;
    }
    let over = image::headroom(kernel.len() as u64);
    if over < 0 {
        eprintln!("wrap: bzImage is {} B, {} B over CEFDK's bootlinux window — \
                   it would overwrite the loader mid-copy and not boot",
                  kernel.len(), -over);
        return false;
    }

    let out = match image::container(&kernel, header.as_deref()) {
        Ok(v) => v,
        Err(e) => { eprintln!("wrap: {e}"); return false; }
    };
    if let Err(e) = std::fs::write(dst, &out) {
        eprintln!("wrap: {}: {e}", dst.display());
        return false;
    }

    let sw = image::size_word(out.len());
    println!("wrap: bzImage {} bytes, container {} bytes ({} B headroom)",
             kernel.len(), out.len(), over);
    // Not stored in the file: the eMMC boot path reads this big-endian total at
    // raw offset 0x200 of the DEVICE, and the installer writes it there.
    println!("wrap: wrote {}  (eMMC size word for the flasher: 0x{:02x}{:02x}{:02x}{:02x} BE)",
             dst.display(), sw[0], sw[1], sw[2], sw[3]);
    true
}

/// Ask before writing. One place, so every flow phrases it the same way.
fn confirm(what: &str) -> bool {
    use std::io::Write;
    eprint!("\n  {what}? [y/N] ");
    std::io::stdout().flush().ok();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).ok();
    matches!(line.trim(), "y" | "yes")
}

/// `--netconsole <ip>[:port]` — where the box should send its kernel log while
/// it boots. Worth passing: that window is the only part of a kexec install a
/// serial cable can see and SSH cannot. The engine resolves the listener's MAC
/// from the box, so only an address is needed here.
fn netconsole_arg(rest: &[String]) -> Option<(String, u16)> {
    let v = rest.windows(2).find(|w| w[0] == "--netconsole").map(|w| w[1].clone())?;
    match v.split_once(':') {
        Some((i, p)) => Some((i.to_string(), p.parse().unwrap_or(6666))),
        None => Some((v, 6666)),
    }
}

/// `boot [HOST]` — re-enter an installed openHC (HC-800, IO Extender).
fn boot(rest: &[String]) -> bool {
    use ohc_flash_core::board::Family;
    let Some((_host, ssh)) = connect(rest) else { return false };
    let id = tp::identify(&ssh);
    let r = match id.board.map(|b| b.family) {
        Some(Family::Hc) => hc800::boot_installed(&ssh, &Progress::stdout()),
        Some(Family::Iox) => iox::boot_installed(&ssh, &Progress::stdout()),
        Some(Family::Omap) => match Release::open(&images_arg(rest)) {
            Ok(rel) => hc250::boot_installed(&ssh, &rel, &Progress::stdout()),
            Err(e) => { eprintln!("  the HC-250 needs its release (--images): {e}"); return false }
        },
        _ => { eprintln!("  `boot` is for the HC-800, HC-250 and IO Extender; this is {}", id.describe()); return false }
    };
    if let Err(e) = r {
        eprintln!("  {e:#}");
        return false;
    }
    true
}

/// `sh [HOST] <command>` — run something on a unit.
///
/// Folded in from what used to be tools/ohc-hc800, along with `push`, `log` and
/// `reset`. That script grew during HC-800 bring-up, when the flasher had no
/// support for the board at all, and by the time it did the two had become two
/// implementations of the same discovery — which is not an abstract cost: the
/// stale-ARP rule that keeps a dead address out of the results was fixed in the
/// script and not here, so the same operator got different answers from the two
/// tools on the same network.
fn shell(rest: &[String]) -> bool {
    // HOST is REQUIRED here, unlike the install commands. Those can guess,
    // because a wrong guess only costs a refused connection; `sh` would
    // otherwise have to decide whether a bare first argument is an address or
    // the first word of the command, and every rule for that is a guess that
    // eventually runs the wrong thing on the wrong box.
    let args: Vec<&String> = rest.iter().filter(|a| !a.starts_with("--")).collect();
    if args.len() < 2 {
        eprintln!("usage: ohc-flash sh <host> <command>");
        return false;
    }
    let Some((_h, ssh)) = connect(rest) else { return false };
    let command = args[1..].iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ");
    match ssh.run(&command, false) {
        Ok(out) => {
            print!("{out}");
            true
        }
        Err(e) => {
            eprintln!("  {e}");
            false
        }
    }
}

/// `push [HOST] <file>...` — copy files into /tmp on a unit.
fn push(rest: &[String]) -> bool {
    // Same rule as `sh`: host first, then the files.
    let args: Vec<&String> = rest.iter().filter(|a| !a.starts_with("--")).collect();
    if args.len() < 2 {
        eprintln!("usage: ohc-flash push <host> <file>...");
        return false;
    }
    for f in &args[1..] {
        if !Path::new(f.as_str()).is_file() {
            eprintln!("  no such file: {f}");
            return false;
        }
    }
    let Some((_h, ssh)) = connect(rest) else { return false };
    for f in &args[1..] {
        let Ok(data) = std::fs::read(f.as_str()) else {
            eprintln!("  cannot read {f}");
            return false;
        };
        let base = Path::new(f.as_str())
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if let Err(e) = ssh.put_stream(&data, &format!("cat > /tmp/{base}")) {
            eprintln!("  {e}");
            return false;
        }
        println!("  /tmp/{base}  {} B", data.len());
    }
    true
}

/// `log [--port N]` — listen for netconsole.
///
/// The boot log is the one thing that cannot be recovered afterwards: by the
/// time a box is up, the messages explaining why it nearly wasn't are gone. Run
/// this BEFORE an install that passes --netconsole.
fn log(rest: &[String]) -> bool {
    let port: u16 = rest
        .windows(2)
        .find(|w| w[0] == "--port")
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(6666);
    let sock = match std::net::UdpSocket::bind(("0.0.0.0", port)) {
        Ok(s) => s,
        Err(e) => {
            // A second listener binds nothing and prints nothing, which looks
            // exactly like a box that has stopped talking. Say so instead.
            eprintln!("  cannot listen on udp/{port}: {e}");
            return false;
        }
    };
    eprintln!("  netconsole listener on udp/{port} — Ctrl-C to stop");
    let mut buf = [0u8; 2048];
    loop {
        match sock.recv_from(&mut buf) {
            Ok((n, _)) => {
                print!("{}", String::from_utf8_lossy(&buf[..n]));
                if !buf[..n].ends_with(b"\n") {
                    println!();
                }
                use std::io::Write;
                std::io::stdout().flush().ok();
            }
            Err(e) => { eprintln!("  {e}"); return false }
        }
    }
}

/// `reset [HOST]` — sysrq reboot.
///
/// Goes through the kernel, not init, so it still works when userspace is too
/// wedged to run `reboot`. On an HC-800 the unit comes back on stock Control4,
/// because openHC hands the GRUB default back as it boots.
fn reset(rest: &[String]) -> bool {
    let Some((host, ssh)) = connect(rest) else { return false };
    eprintln!("  sysrq-reboot on {host}");
    // ONE attempt, no retry: the connection dying is the intended outcome, so
    // retrying it just spends ssh timeouts before the operator learns anything.
    let _ = ssh.run("echo 1 > /proc/sys/kernel/sysrq; echo b > /proc/sysrq-trigger", false);
    eprintln!("  sent. It takes a fresh DHCP lease, so find it by MAC: ohc-flash discover");
    true
}

/// `kexec [HOST] --images <dir> [--cmdline <str>]` -- RAM-boot a kernel from a
/// running openHC.
///
/// The EA test loop: the installed openHC self-boots from eMMC, this swaps in a
/// test kernel without the ID button, and a reboot (the test kernel's own, or a
/// power cycle) lands back on the installed openHC. Nothing is written to flash.
/// Unlike a CEFDK netboot this is not a cold start: the new kernel inherits
/// whatever state the running one left in the hardware.
fn kexec(rest: &[String]) -> bool {
    let images = images_arg(rest);
    let rel = match Release::open(&images) { Ok(r) => r, Err(e) => { eprintln!("  {e}"); return false } };
    let Some(kernel) = rel.get("bzImage") else {
        eprintln!("  {} has no bzImage", rel.source);
        return false;
    };
    let cmdline = rest.windows(2).find(|w| w[0] == "--cmdline").map(|w| w[1].clone())
        .unwrap_or_else(|| cefdk::RAMBOOT_CMDLINE.to_string());
    // The host is the first bare word that is not a flag's value.
    let flagged: Vec<&String> = rest.windows(2).filter(|w| w[0].starts_with("--")).map(|w| &w[1]).collect();
    let host_rest: Vec<String> = rest.iter().filter(|a| !flagged.contains(a)).cloned().collect();
    let Some((host, ssh)) = connect(&host_rest) else { return false };

    let put = |data: &[u8], path: &str| match ssh.put_stream(data, &format!("cat > {path}")) {
        Ok(_) => { println!("  {path}  {} B", data.len()); true }
        Err(e) => { eprintln!("  {e}"); false }
    };
    if !put(kernel, "/tmp/ohc-kexec-bzImage") {
        return false;
    }
    let initrd = match rel.get("rootfs.cpio.gz") {
        Some(rd) if put(rd, "/tmp/ohc-kexec-initrd") => " --initrd=/tmp/ohc-kexec-initrd",
        Some(_) => return false,
        None => "",
    };
    let quoted = cmdline.replace('\'', "'\\''");
    let load = format!("kexec -l /tmp/ohc-kexec-bzImage{initrd} --command-line='{quoted}'");
    if let Err(e) = ssh.run(&load, true) {
        eprintln!("  kexec -l failed: {e}");
        return false;
    }
    println!("  loaded; command line: {cmdline}");
    // Detached, so this session returns before the kernel it is talking to goes
    // away. The connection dropping afterwards is the expected outcome.
    let _ = ssh.run("sync; (sleep 1; kexec -e) </dev/null >/dev/null 2>&1 &", false);
    println!("  kexec -e sent to {host} -- the new kernel is starting (watch the serial console)");
    true
}

/// `uninstall [HOST]` — boot stock again (HC-800, IO Extender).
fn uninstall(rest: &[String]) -> bool {
    use ohc_flash_core::board::Family;
    let Some((_host, ssh)) = connect(rest) else { return false };
    let id = tp::identify(&ssh);
    if id.board.map(|b| b.family) == Some(Family::Omap) {
        let rel = match Release::open(&images_arg(rest)) {
            Ok(r) => r,
            Err(e) => { eprintln!("  the HC-250 needs its release (--images): {e}"); return false }
        };
        if !rest.iter().any(|a| a == "--yes") && !confirm("boot stock from the NAND again (openHC stays on the SD)") {
            return false;
        }
        if let Err(e) = hc250::uninstall(&ssh, &rel, &Progress::stdout()) {
            eprintln!("  {e:#}");
            return false;
        }
        return true;
    }
    let (what, f): (&str, fn(&tp::ssh::Ssh, &Progress) -> anyhow::Result<()>) = match id.board.map(|b| b.family) {
        Some(Family::Hc) => ("remove the openHC entry and restore the stock menu.lst", hc800::uninstall),
        Some(Family::Iox) => ("set U-Boot's bootcmd back to stock", iox::uninstall),
        _ => { eprintln!("  `uninstall` is for the HC-800, HC-250 and IO Extender; this is {}", id.describe()); return false }
    };
    if !rest.iter().any(|a| a == "--yes") && !confirm(what) {
        return false;
    }
    if let Err(e) = f(&ssh, &Progress::stdout()) {
        eprintln!("  {e:#}");
        return false;
    }
    true
}

/// `restore [HOST]` — put a board back the way it shipped, on any board.
///
/// IO Extender: U-Boot's factory bootcmd, our variables gone, the slot erased.
/// HC-800, EA and CA-1: openHC replaced stock's root there, so each hands the box
/// to Control4's own recovery, started by software instead of the button.
fn restore(rest: &[String]) -> bool {
    use ohc_flash_core::board::Family;
    let Some((_host, ssh)) = connect(rest) else { return false };
    let id = tp::identify(&ssh);
    println!("  target: {}", id.describe());
    let (what, f): (&str, fn(&tp::ssh::Ssh, &Progress) -> anyhow::Result<()>) = match id.board.map(|b| b.family) {
        Some(Family::Iox) => ("restore U-Boot's factory boot and erase the openHC slot", iox::restore),
        Some(Family::Hc) => ("boot Control4's factory-restore system and let it wipe openHC", hc800::restore),
        Some(Family::Ea) => ("put Control4's kernel and firmware back, clear openHC's autoscript and reimage p1 from the recovery partition", ea::restore),
        Some(Family::Ca) => ("delete openHC's boot files and run Control4's factoryrestore once", ca1::restore),
        Some(Family::Omap) => ("put Control4's IO firmware back and run its factory restore once", hc250::restore),
        None => { eprintln!("  refusing to restore an unidentified board"); return false }
    };
    if !rest.iter().any(|a| a == "--yes") && !confirm(what) {
        return false;
    }
    // An EA can take its restore boot-init from a local release instead of GitHub.
    let images = rest.windows(2).find(|w| w[0] == "--images").map(|w| PathBuf::from(&w[1]));
    let r = match (id.board.map(|b| b.family), images) {
        (Some(Family::Ea), Some(dir)) => ea::restore_with(&ssh, Some(&dir), &Progress::stdout()),
        _ => f(&ssh, &Progress::stdout()),
    };
    if let Err(e) = r {
        eprintln!("  {e:#}");
        return false;
    }
    true
}

/// `--with`: what goes on the box (`--control4` is the old spelling).
fn with_arg(rest: &[String]) -> Option<Install> {
    if rest.iter().any(|a| a == "--control4") {
        return Some(Install::Control4);
    }
    match rest.windows(2).find(|w| w[0] == "--with") {
        None => Some(Install::Openhc),
        Some(w) => Install::parse(&w[1]).or_else(|| {
            let all: Vec<_> = Install::ALL.iter().map(|i| i.name()).collect();
            eprintln!("  unknown --with '{}' (one of: {})", w[1], all.join(", "));
            None
        }),
    }
}

/// `--zigbee`: which Zigbee a Control4 controller's radio runs.
fn zigbee_arg(rest: &[String]) -> Option<Zigbee> {
    match rest.windows(2).find(|w| w[0] == "--zigbee") {
        None => Some(Zigbee::Openhc),
        Some(w) => Zigbee::parse(&w[1]).or_else(|| {
            eprintln!("  unknown --zigbee '{}' (openhc or control4)", w[1]);
            None
        }),
    }
}

/// `install`, then with `--with control4` make the new openHC box a Control4
/// controller again once it is back up — wherever its new DHCP lease put it.
fn install(rest: &[String]) -> bool {
    let (Some(with), Some(zigbee)) = (with_arg(rest), zigbee_arg(rest)) else { return false };
    if with.addon().is_some() {
        return install_with_addon(rest, with);
    }
    if with != Install::Control4 {
        return install_image(rest, with);
    }
    let Some(host) = rest.iter().find(|a| !a.starts_with("--")).cloned().or_else(auto_host) else {
        return false;
    };
    // The MAC finds it again after the reboot; ask before the install, while it answers.
    let mac = tp::discover(false).into_iter().find(|f| f.ip == host).and_then(|f| f.mac);
    let forced = rest.windows(2).find(|w| w[0] == "--board").and_then(|w| board::by_name(&w[1]));
    let Some(board) = forced.or_else(|| connect(rest).and_then(|(_, s)| tp::identify(&s).board)) else {
        eprintln!("  the board is not known; pass --board <name>");
        return false;
    };
    if !install_image(rest, with) {
        return false;
    }
    if !control4::runs_on_box(board) {
        return control4_driver_only(&host, board);
    }
    if ["--dry-run", "--no-wait", "--ram-only"].iter().any(|f| rest.iter().any(|a| a == f)) {
        println!("  (Control4 skipped: the install did not finish here; run `ohc-flash control4 <ip>` once openHC is up)");
        return true;
    }
    let p = Progress::stdout();
    let bundle = match control4::fetch(&control4::driver_dir(), board, true, &p) {
        Ok(b) => b,
        Err(e) => { eprintln!("  openHC is installed, but the Control4 extension: {e:#}"); return false; }
    };
    let Some((ip, ssh)) = control4::find_again(&host, mac.as_deref(), 300, &p) else {
        eprintln!("  openHC did not come back within 300s. Once it is up: ohc-flash control4 <ip>");
        return false;
    };
    control4_install(&ip, &ssh, &bundle, zigbee)
}

/// Home Assistant / Music Assistant: openhc-debian's image, then once the box
/// is back, the add-on over SSH.
fn install_with_addon(rest: &[String], with: Install) -> bool {
    let Some(host) = rest.iter().find(|a| !a.starts_with("--")).cloned().or_else(auto_host) else {
        return false;
    };
    let mac = tp::discover(false).into_iter().find(|f| f.ip == host).and_then(|f| f.mac);
    if !install_image(rest, with) {
        return false;
    }
    if ["--dry-run", "--no-wait", "--ram-only", "--self-install"].iter().any(|f| rest.iter().any(|a| a == f)) {
        println!("  (the add-on is not installed: run `ohc-flash install` without that flag, or install.sh by hand once the box is up)");
        return true;
    }
    let p = Progress::stdout();
    let Some((ip, ssh)) = control4::find_again(&host, mac.as_deref(), 300, &p) else {
        eprintln!("  openhc-debian is installed, but the box did not come back within 300s");
        return false;
    };
    if let Err(e) = with.install_addon(&ssh, &p) {
        eprintln!("  openhc-debian is installed, but the add-on failed: {e:#}");
        return false;
    }
    println!("\n  {ip}: {} is installing itself (20-40 minutes on first start).", with.title());
    if with == Install::HomeAssistant {
        println!("    Home Assistant:  http://{ip}:8123");
    }
    println!("    Music Assistant: http://{ip}:8095");
    println!("    openHC:          http://{ip}/");
    true
}

/// `control4` — make a box already running openHC a Control4 controller again.
fn control4_cmd(rest: &[String]) -> bool {
    let Some((host, ssh)) = connect(rest) else { return false };
    if !ssh.test("-f /etc/openhc-release") {
        eprintln!("  {host} is not running openHC — install it first (ohc-flash install --control4)");
        return false;
    }
    let Some(zigbee) = zigbee_arg(rest) else { return false };
    let Some(board) = tp::identify(&ssh).board else {
        eprintln!("  could not tell which board {host} is");
        return false;
    };
    if !control4::runs_on_box(board) {
        return control4_driver_only(&host, board);
    }
    let p = Progress::stdout();
    match control4::fetch(&control4::driver_dir(), board, true, &p) {
        Ok(b) => control4_install(&host, &ssh, &b, zigbee),
        Err(e) => { eprintln!("  {e:#}"); false }
    }
}

/// A board with no on-screen view in openHC yet (HC-250, CA-1, IO Extender):
/// nothing goes on the box, and the driver gives Composer its IO.
fn control4_driver_only(host: &str, board: &board::Board) -> bool {
    match control4::fetch(&control4::driver_dir(), board, false, &Progress::stdout()) {
        Ok(b) => {
            println!("\n  This board has no on-screen navigator in openHC yet; its IO goes into Control4. In Composer Pro:");
            println!("    1. Driver → Add Driver… {}", b.driver.display());
            println!("    2. On the Network tab, identify its openHC Controller connection as {host}");
            println!("       (ohc-flash discover finds it if a reboot gave it a new address)");
            println!("    3. Bind the relays, contacts, IR and serial it has");
            true
        }
        Err(e) => { eprintln!("  {e:#}"); false }
    }
}

fn control4_install(host: &str, ssh: &tp::Ssh, b: &control4::Bundle, zigbee: Zigbee) -> bool {
    if let Err(e) = control4::install(ssh, b, zigbee, &Progress::stdout()) {
        eprintln!("  {e:#}");
        return false;
    }
    println!("\n  {host} is a Control4 controller again. In Composer Pro:");
    println!("    1. Driver → Add Driver… {}", b.driver.display());
    println!("    2. Add the openHC box from the discovered devices — it fills in its own address");
    println!("    3. Bind HDMI to the TV's input, and the IO the box has");
    true
}

fn install_image(rest: &[String], with: Install) -> bool {
    let dry = rest.iter().any(|a| a == "--dry-run");
    let yes = rest.iter().any(|a| a == "--yes");
    let Some((host, ssh)) = connect(rest) else { return false };
    let forced = rest.windows(2).find(|w| w[0] == "--board").map(|w| w[1].clone());
    let mut id = tp::identify(&ssh);
    report_unknown(&id);
    let board = if let Some(name) = forced {
        match board::by_name(&name) {
            Some(b) => {
                println!("  target: {} ({}) [forced]", b.name, b.desc);
                if id.certain() && id.board.is_some_and(|d| d.name != b.name) {
                    println!("  WARNING: this unit identifies as {}", id.describe());
                }
                // A forced board is also the identity the method selection uses:
                // an unread revision leaves id.board None, and method::choose
                // would reject every method as "board not identified".
                id.board = Some(b);
                b
            }
            None => { eprintln!("  unknown board '{name}'"); return false; }
        }
    } else {
        println!("  target: {}", id.describe());
        if !id.certain() {
            eprintln!("  refusing to install without a definite board — pass --board <name>");
            return false;
        }
        id.board.unwrap()
    };

    let prefer = match rest.windows(2).find(|w| w[0] == "--method").map(|w| w[1].as_str()) {
        Some(name) => match method::METHODS.iter().find(|m| m.name() == name) {
            Some(&m) => Some(m),
            None => { eprintln!("  unknown method '{name}'"); return false; }
        },
        None => None,
    };
    let (Some(m), rej) = method::choose(&id, prefer) else { eprintln!("  no method applies"); return false };
    for (rm, why) in &rej { println!("  (not {}: {why})", rm.name()); }
    let pl = method::plan(board, m);
    println!("  method: {} — {}", m.name(), m.summary());
    for s in pl.steps.iter().chain(&with.steps(board)) { println!("    - {s}"); }
    for w in &pl.writes { println!("    ! {w}"); }
    println!("  recovery: {}", pl.reversible);

    if !with.fits(board) {
        eprintln!("  {} is not available for the {}", with.title(), board.name);
        return false;
    }
    let images = match rest.windows(2).find(|w| w[0] == "--images") {
        Some(w) => PathBuf::from(&w[1]),
        None => match with.fetch_image(board, &Progress::stdout()) {
            Ok(p) => p,
            Err(e) => { eprintln!("  {e:#}"); return false }
        },
    };
    let rel = match Release::open(&images) { Ok(r) => r, Err(e) => { eprintln!("  {e}"); return false } };
    println!("  installing: {} ({})", with.title(), images.display());
    if dry { println!("\n  (dry run — nothing written)"); return true; }

    // The HC-800 flows are single-stage; the EA network flow is not, so they
    // part company here rather than pretending to share a shape.
    if matches!(m, Method::Kexec | Method::Grub) {
        if !yes && !confirm(match m {
            Method::Kexec => "start openHC from RAM (writes nothing)",
            _ if with.addon().is_some() => {
                "write openhc-debian's root, the kernel partition and the bootloader, and reboot into it"
            }
            _ => "write the kernel partition and the bootloader",
        }) {
            return false;
        }
        let p = Progress::stdout();
        let r = match m {
            Method::Kexec if board.family == board::Family::Omap => hc250::kexec(&ssh, &rel, &p),
            Method::Kexec => {
                let nc = netconsole_arg(rest);
                hc800::kexec(&ssh, &rel, nc.as_ref().map(|(i, p)| (i.as_str(), *p)), &p)
            }
            _ => hc800::install_grub(&ssh, &rel, rest.iter().any(|a| a == "--boot-once"), &p),
        };
        if let Err(e) = r { eprintln!("  {e:#}"); return false; }
        return true;
    }

    if m == Method::Nand {
        if !yes && !confirm("write openHC to the NAND and point U-Boot at it") {
            return false;
        }
        if let Err(e) = iox::install_nand(&ssh, &rel, &Progress::stdout()) {
            eprintln!("  {e:#}");
            return false;
        }
        if let Ok(st) = iox::status(&ssh) {
            for (k, v) in st { println!("    {k} = {v}"); }
        }
        return true;
    }

    if m == Method::Sd {
        if !yes && !confirm("put openHC on the SD card and point U-Boot at it (reboots the box three times)") {
            return false;
        }
        if let Err(e) = hc250::install_sd(&ssh, &rel, &Progress::stdout()) {
            eprintln!("  {e:#}");
            return false;
        }
        return true;
    }

    if m == Method::Uboot {
        if !yes && !confirm("re-image p2 (the root, /data with it) through a one-boot RAM installer") {
            return false;
        }
        if let Err(e) = ca1::install(&ssh, &rel, &Progress::stdout()) {
            eprintln!("  {e:#}");
            return false;
        }
        return true;
    }

    if m != Method::Network {
        eprintln!("  {} is not wired into the CLI yet", m.name());
        return false;
    }
    if network::p1_holds_openhc(&ssh) {
        println!("\n  WARNING: p1 already holds openHC. This re-images p1: everything on it");
        println!("  (/opt, /root, /etc config, ssh keys) is lost. Back it up first.");
        if !yes && !confirm("re-image p1 and proceed with stage 1 (RAM installer)") { return false; }
    } else if !yes && !confirm("proceed with stage 1 (RAM installer)") {
        return false;
    }

    let p = Progress::stdout();
    // The tiny self-installer is opt-in, NOT the default. It writes a separate
    // boot-init whose only job is to lay down p1 on first boot, so a fault in it
    // (a missing dynamic loader, say) leaves a box that loads a kernel and then
    // dies with a garbled console and no network — recoverable only over serial
    // in manufacturing mode. The two-stage flow keeps the full initramfs, which
    // stays reachable over SSH at every step.
    if rest.iter().any(|a| a == "--self-install") {
        if let Err(e) = network::install_self(&ssh, &rel, board.secure_boot, &p) {
            eprintln!("  install failed: {e:#}");
            return false;
        }
        println!("\n  done — the box is rebooting; first boot self-installs p1 and pivots.");
        return true;
    }
    // Stage 1: kernel + the tiny networked boot-init into raw eMMC slots and a
    // RAM-boot autoscript, then reboot into boot-init (see network::stage1 for
    // which autoscript scheme a given box gets).
    let sizes = match network::stage1(&ssh, &rel, board.secure_boot, &p) {
        Ok(s) => s,
        Err(e) => { eprintln!("  install failed: {e:#}"); return false; }
    };
    if rest.iter().any(|a| a == "--ram-only") || rest.iter().any(|a| a == "--no-wait") {
        println!("\n  done — the box is rebooting into openHC (RAM). Give it ~90s.");
        return true;
    }
    // Stage 2: once boot-init is up, stream the real rootfs to p1. The same
    // RAM-boot autoscript then pivots to p1 on the next reboot (/init checks for
    // /etc/openhc-release), so persistence needs no autoscript rewrite.
    println!("  waiting up to 300s for boot-init (RAM) to come up...");
    let ssh2 = match tp::wait_for_login(&host, 300) {
        Some(s) => { println!("  — up; writing the persistent rootfs to p1"); s }
        None => {
            eprintln!("  no SSH within 300s. When openHC is up, run:  ohc-flash rootfs {host} --images {}", images.display());
            return false;
        }
    };
    if let Err(e) = network::stage2_write_rootfs(&ssh2, &rel, sizes, &p) {
        eprintln!("  stage 2 (p1) failed: {e:#}");
        eprintln!("  openHC still auto-boots from RAM; p1 persistence is not set up.");
        return false;
    }
    println!("\n  done — rebooting into openHC on p1 (persistent).");
    true
}

/// `netboot` — the EA bring-up loop: boot openHC into RAM from CEFDK's
/// manufacturing shell without writing anything to the box.
///
/// Unlike the other subcommands this one does NOT connect over SSH first: the
/// box is in the CEFDK bootloader with no OS, reachable only over serial. It
/// binds the privileged BOOTP/TFTP ports, so it must be run under sudo.
fn netboot_cmd(rest: &[String]) -> bool {
    let flag = |name: &str| rest.windows(2).find(|w| w[0] == name).map(|w| w[1].clone());

    let Some(serial) = flag("--serial") else {
        eprintln!("  netboot needs --serial <dev> (the CEFDK console, e.g. /dev/tty.usbserial-XXXX)");
        return false;
    };
    let Some(mac) = flag("--mac") else {
        eprintln!("  netboot needs --mac <aa:bb:cc:dd:ee:ff> (the target's, so only it is answered)");
        return false;
    };
    // The server IP is this host on the bring-up link; there is no safe default
    // (a machine has several addresses), so require it rather than guess wrong.
    let Some(server_ip) = flag("--server-ip") else {
        eprintln!("  netboot needs --server-ip <ip> (this host's address on the link to the EA)");
        return false;
    };
    let box_ip = flag("--box-ip").unwrap_or_else(|| "10.0.0.200".into());
    let cmdline = flag("--cmdline").unwrap_or_else(|| cefdk::RAMBOOT_CMDLINE.to_string());
    // BOOTP replies go to the server's /24 broadcast unless told otherwise;
    // a link-local /16 point-to-point link needs --broadcast 255.255.255.255.
    let broadcast = flag("--broadcast");
    let wait = !rest.iter().any(|a| a == "--no-wait");
    // --shell-only: drop CEFDK to its shell and stop there, releasing the serial
    // (no ramboot). For MFH/script work by hand at the shell.
    let shell_only = rest.iter().any(|a| a == "--shell-only");

    let images = images_arg(rest);
    let rel = match Release::open(&images) { Ok(r) => r, Err(e) => { eprintln!("  {e}"); return false } };

    if shell_only {
        println!("  netboot {mac}: drop CEFDK to its shell (nothing booted or written)");
    } else {
        println!("  netboot {mac}: kernel+initramfs into RAM (server {server_ip}, box {box_ip})");
        println!("  serving {} over TFTP; nothing is written to the box", rel.source);
    }
    let p = Progress::stdout();
    match netboot(&serial, &rel, &server_ip, &box_ip, &mac, &cmdline, broadcast.as_deref(), wait, shell_only, &p) {
        Ok(()) if shell_only => { println!("\n  done — the box is at the CEFDK shell; the serial port is free."); true }
        Ok(()) => { println!("\n  done — openHC was netbooted into RAM."); true }
        Err(e) => { eprintln!("  netboot failed: {e:#}"); false }
    }
}

fn rootfs(rest: &[String]) -> bool {
    let yes = rest.iter().any(|a| a == "--yes");
    let Some((host, ssh)) = connect(rest) else { return false };
    let images = images_arg(rest);
    let rel = match Release::open(&images) { Ok(r) => r, Err(e) => { eprintln!("  {e}"); return false } };
    println!("  {host}: writing openHC rootfs to p1 (stage 2)");
    if !yes {
        eprint!("  the box must be running from RAM (not p1). proceed? [y/N] ");
        use std::io::Write; std::io::stdout().flush().ok();
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).ok();
        if !matches!(line.trim(), "y" | "yes") { return false; }
    }
    let p = Progress::stdout();
    match network::stage2_write_rootfs(&ssh, &rel, None, &p) {
        Ok(()) => { println!("\n  done — the box is rebooting into openHC on p1."); true }
        Err(e) => { eprintln!("  stage 2 failed: {e:#}"); false }
    }
}

/// Netboot a box whose console is unreachable.
///
/// The case this is for: a Control4 U-Boot with `run tst` armed DHCPs, then
/// TFTPs from a `serverip` that no longer exists, and drops to a prompt nobody
/// can see. It answers no TCP and ignores ICMP, so it looks bricked — but it
/// still broadcasts a DISCOVER on every power cycle, and `dhcp` takes serverip
/// from the OFFER rather than from its saved environment.
///
/// --mac is required and there is no serve-everyone mode on purpose: this runs
/// on a live home network, and every reply is gated on that one address.
fn netboot_dhcp(rest: &[String]) -> bool {
    let arg = |k: &str| rest.windows(2).find(|w| w[0] == k).map(|w| w[1].clone());

    let Some(mac_s) = arg("--mac") else {
        eprintln!("usage: ohc-flash netboot --mac <MAC> --image <FILE> --client-ip <ADDR>");
        eprintln!("  the MAC is required: this answers exactly one box and ignores every other.");
        return false;
    };
    let Some(mac) = tp::netboot::parse_mac(&mac_s) else {
        eprintln!("  '{mac_s}' is not a MAC address");
        return false;
    };
    let refuse = rest.iter().any(|a| a == "--refuse");

    // A board's bootloader may have its netboot addresses compiled in. Those
    // are board facts and live in core; the flags below only override them.
    let profile = arg("--board")
        .as_deref()
        .and_then(board::by_name)
        .and_then(|b| b.netboot);
    if let Some(p) = profile {
        println!("  board profile: serverip {} (hardcoded in this board's U-Boot), \
                  offering {}", p.server_ip, p.client_ip);
    }
    let image = match arg("--image").map(PathBuf::from) {
        Some(p) => p,
        None if refuse => PathBuf::new(),
        None => {
            eprintln!("  --image <FILE> is required (the kernel to serve)");
            return false;
        }
    };
    // Checked HERE, not by serve(), so a typo does not first print
    // "POWER-CYCLE THE BOX NOW" and then admit it has nothing to serve.
    if !refuse && !image.is_file() {
        eprintln!("  no image at {}", image.display());
        return false;
    }

    let ipv4 = |v: &str, what: &str| -> Option<std::net::Ipv4Addr> {
        match v.parse() {
            Ok(a) => Some(a),
            Err(_) => { eprintln!("  '{v}' is not an IPv4 address ({what})"); None }
        }
    };

    // Explicit flag wins; otherwise the board profile; otherwise ask.
    let client_raw = arg("--client-ip")
        .or_else(|| profile.map(|p| p.client_ip.to_string()));
    let Some(client_raw) = client_raw else {
        eprintln!("  --client-ip <ADDR> is required (or pass --board so the profile supplies it)");
        return false;
    };
    let Some(client_ip) = ipv4(&client_raw, "--client-ip") else { return false };

    let server_ip = match arg("--server-ip").or_else(|| profile.map(|p| p.server_ip.to_string())) {
        Some(v) => match ipv4(&v, "--server-ip") { Some(a) => a, None => return false },
        // Ask the routing table which of our addresses faces that box, so the
        // common case needs no flag and a multi-homed host still gets it right.
        None => match tp::netboot::local_ip_towards(client_ip) {
            Some(a) => a,
            None => {
                eprintln!("  cannot work out which local address faces {client_ip}; pass --server-ip");
                return false;
            }
        },
    };

    // THE CHECK THAT SAVES AN EVENING. A bootloader with a hardcoded serverip
    // ignores whatever the DHCP offer says and TFTPs to that address, so if
    // this host does not hold it the request goes nowhere — and the only
    // symptom is a box retrying forever with nothing in our log at all.
    if tp::netboot::interface_holding(server_ip).is_none() {
        eprintln!("  this machine does not hold {server_ip}, and this board's bootloader");
        eprintln!("  will TFTP to exactly that address no matter what we offer it.");
        eprintln!();
        eprintln!("  add it first:");
        #[cfg(target_os = "macos")]
        eprintln!("    sudo ifconfig en0 alias {server_ip} 255.255.255.0");
        #[cfg(not(target_os = "macos"))]
        eprintln!("    sudo ip addr add {server_ip}/24 dev eth0");
        return false;
    }

    let netmask = match arg("--netmask") {
        Some(v) => match ipv4(&v, "--netmask") { Some(a) => a, None => return false },
        None => std::net::Ipv4Addr::new(255, 255, 255, 0),
    };
    let bootfile = arg("--bootfile")
        .or_else(|| profile.map(|p| p.bootfile.to_string()))
        .unwrap_or_else(|| {
            tp::netboot::default_bootfile(arg("--board").as_deref().unwrap_or("ioxv1"))
        });
    let minutes: u64 = arg("--minutes").and_then(|v| v.parse().ok()).unwrap_or(10);

    println!("  netboot: answering {} and nothing else", tp::netboot::format_mac(&mac));
    println!("    offering   {client_ip}  netmask {netmask}");
    println!("    serverip   {server_ip}  bootfile {bootfile}");
    if refuse {
        println!("    serving    NOTHING — refusing the transfer on purpose, so a");
        println!("               bootloader that retries forever gives up and boots");
        println!("               whatever it would have booted without us");
    } else {
        println!("    serving    {}", image.display());
    }
    println!("\n  POWER-CYCLE THE BOX NOW — listening for {minutes} minutes.\n");

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ignored = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let acked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

    // A watcher, so the run ends by saying whether the box actually came up
    // rather than leaving the operator to go and check. It only starts probing
    // once we have ACKed, because before that there is nothing to wait for.
    let (w_stop, w_acked) = (stop.clone(), acked.clone());
    let watcher = std::thread::spawn(move || {
        while !w_stop.load(std::sync::atomic::Ordering::Relaxed) {
            if w_acked.load(std::sync::atomic::Ordering::Relaxed)
                && tp::ssh_port_open(&client_ip.to_string())
            {
                println!("  --> {client_ip} is answering SSH. It booted.");
                return true;
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
        false
    });

    let (ig, ak) = (ignored.clone(), acked.clone());
    let cfg = tp::netboot::Config { mac, client_ip, server_ip, netmask, image, bootfile, refuse };
    let served = tp::netboot::serve(
        cfg,
        std::time::Duration::from_secs(minutes * 60),
        stop.clone(),
        move |e| {
            use std::sync::atomic::Ordering::Relaxed;
            use tp::netboot::Event::*;
            match e {
                Listening { dhcp, tftp, iface } => match iface {
                    Some(i) => println!("  listening: dhcp/{dhcp} tftp/{tftp} pinned to {i}"),
                    // Worth shouting about: unpinned means replies follow the
                    // routing table, which on a multi-homed host is how they end
                    // up on the wrong LAN while still reporting success.
                    None => println!(
                        "  listening: dhcp/{dhcp} tftp/{tftp} — NOT pinned to an interface; \
                         replies follow the routing table"
                    ),
                },
                Dhcp { saw, replied: Some(kind) } => {
                    if matches!(kind, tp::netboot::DhcpMessageType::Ack) {
                        ak.store(true, Relaxed);
                    }
                    println!("  dhcp  {saw:?} -> {kind:?}");
                }
                Dhcp { saw, replied: None } => println!("  dhcp  {saw:?} (nothing to say)"),
                // Counted, not printed: on a live network this is every other
                // machine's lease renewal, and it would bury the lines that matter.
                Ignored { .. } => { ig.fetch_add(1, Relaxed); }
                Failed { what } => eprintln!("  !     {what}"),
            }
        },
    );

    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let booted = watcher.join().unwrap_or(false);

    let skipped = ignored.load(std::sync::atomic::Ordering::Relaxed);
    if skipped > 0 {
        println!("\n  ignored {skipped} DHCP packets from other machines");
    }
    match served {
        Err(e) => { eprintln!("  {e}"); false }
        Ok(()) if booted => true,
        Ok(()) if acked.load(std::sync::atomic::Ordering::Relaxed) => {
            println!("  the box took the lease. Watch the tftp lines above for the transfer;");
            println!("  if none appeared, its bootcmd is not netbooting and it needs a console.");
            true
        }
        Ok(()) => {
            eprintln!("  nothing was offered. Either the box was never power-cycled, or another");
            eprintln!("  DHCP server answered first, or the MAC is wrong — check it and retry.");
            false
        }
    }
}
