//! The app is also the CLI: `ohc-flasher <command>`, or the `ohc-flash` link
//! this module puts on PATH (the way editors install their `code` command).

use std::path::{Path, PathBuf};

/// The name the link is installed under, and the name that means "CLI".
pub const NAME: &str = "ohc-flash";

/// CLI arguments, or `None` to open the window. Any argument means CLI, and
/// so does being run as `ohc-flash`. `-psn_…` is what old Finders passed.
pub fn cli_args(argv: impl IntoIterator<Item = String>) -> Option<Vec<String>> {
    let mut it = argv.into_iter();
    let argv0 = it.next().unwrap_or_default();
    let rest: Vec<String> = it.filter(|a| !a.starts_with("-psn_")).collect();
    let stem = Path::new(&argv0).file_stem().and_then(|s| s.to_str()).unwrap_or("");
    (stem == NAME || !rest.is_empty()).then_some(rest)
}

/// Point a CLI run at the console it was started from. A Windows GUI binary
/// starts with none, so its output would go nowhere.
pub fn attach_console() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// Whether this platform gets the "Install command" button. On Windows the
/// .exe is run directly: `ohc-flasher.exe <command>`.
pub fn offered() -> bool {
    !cfg!(windows)
}

fn me() -> Option<PathBuf> {
    std::env::current_exe().ok()?.canonicalize().ok()
}

/// Where the link goes, in order of preference.
fn dirs() -> Vec<PathBuf> {
    if cfg!(target_os = "macos") {
        vec!["/opt/homebrew/bin".into(), "/usr/local/bin".into()]
    } else {
        std::env::var_os("HOME").map(|h| vec![Path::new(&h).join(".local/bin")]).unwrap_or_default()
    }
}

/// The installed link that points at this binary, if there is one.
pub fn installed() -> Option<PathBuf> {
    let me = me()?;
    dirs()
        .into_iter()
        .map(|d| d.join(NAME))
        .find(|l| l.canonicalize().ok().as_deref() == Some(me.as_path()))
}

/// Link `ohc-flash` to this binary. Returns what to tell the user.
pub fn install() -> Result<String, String> {
    let me = me().ok_or("can't find this program on disk")?;
    let path = me.to_string_lossy();
    // A quarantined download runs from a random read-only copy; a link to it
    // breaks on the next launch.
    if path.contains("/AppTranslocation/") {
        return Err("Move openHC Flasher to your Applications folder and open it from there first.".into());
    }
    for dir in dirs() {
        if !cfg!(target_os = "macos") {
            let _ = std::fs::create_dir_all(&dir);
        }
        if let Ok(link) = link_in(&dir, &me) {
            let on_path = std::env::var_os("PATH")
                .is_some_and(|p| std::env::split_paths(&p).any(|d| d == dir));
            let hint = if on_path { String::new() } else { format!(" Add {} to your PATH to use it.", dir.display()) };
            return Ok(format!("Installed: run `{NAME}` in a terminal ({}).{hint}", link.display()));
        }
    }
    if cfg!(target_os = "macos") {
        return admin_link(&me);
    }
    Err(format!("couldn't create {NAME} in {}", dirs().iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(" or ")))
}

/// A link in `dir`, replacing an older link but never a real file.
fn link_in(dir: &Path, target: &Path) -> std::io::Result<PathBuf> {
    if !dir.is_dir() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    let link = dir.join(NAME);
    if let Ok(m) = std::fs::symlink_metadata(&link) {
        if !m.file_type().is_symlink() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        std::fs::remove_file(&link)?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, &link)?;
    Ok(link)
}

/// /usr/local/bin needs an administrator on most Macs: macOS asks for the
/// password itself. The path goes in as an argument, never into the script.
fn admin_link(target: &Path) -> Result<String, String> {
    let out = std::process::Command::new("osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "do shell script \"mkdir -p /usr/local/bin && ln -sfn \" & quoted form of (item 1 of argv) & \" /usr/local/bin/ohc-flash\" with administrator privileges",
            "-e",
            "end run",
        ])
        .arg(target)
        .output()
        .map_err(|e| format!("running osascript: {e}"))?;
    if out.status.success() {
        Ok(format!("Installed: run `{NAME}` in a terminal (/usr/local/bin/{NAME})."))
    } else {
        let msg = String::from_utf8_lossy(&out.stderr);
        if msg.contains("-128") {
            Err("Cancelled.".into())
        } else {
            Err(format!("couldn't install the command: {}", msg.trim()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_double_click_opens_the_window_and_anything_else_is_the_cli() {
        assert_eq!(cli_args(v(&["/Applications/openHC Flasher.app/Contents/MacOS/ohc-flasher"])), None);
        assert_eq!(cli_args(v(&["ohc-flasher", "-psn_0_12345"])), None);
        assert_eq!(cli_args(v(&["ohc-flasher", "discover"])), Some(v(&["discover"])));
        assert_eq!(cli_args(v(&["/usr/local/bin/ohc-flash"])), Some(vec![]));
        assert_eq!(cli_args(v(&["C:\\x\\ohc-flash.exe", "boards"])), Some(v(&["boards"])));
    }
}
