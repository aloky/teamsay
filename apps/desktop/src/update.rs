//! Updates from the releases on GitHub (ADR-0021).
//!
//! The downloads go through the system's own `curl`, which Windows 10 and macOS have: an
//! HTTPS client with its certificates would make TeamSay itself noticeably larger.

use std::process::{Command, Stdio};

const RELEASES: &str = "https://github.com/aloky/teamsay/releases";
/// Where to get it by hand.
pub const SITE: &str = "https://teamsay.novo.kg/#client";
/// Argument of the first start after an update.
pub const UPDATED: &str = "--updated";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("a version of three numbers")
    }

    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = s.trim().split('.').map(|p| p.parse().ok());
        let v = Self(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(v)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

fn curl() -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // By its full path: another one may stand in PATH or next to TeamSay.
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let mut c = Command::new(format!(r"{root}\System32\curl.exe"));
        c.creation_flags(CREATE_NO_WINDOW);
        c
    }
    #[cfg(not(windows))]
    Command::new("/usr/bin/curl")
}

fn run(args: &[&str]) -> anyhow::Result<Vec<u8>> {
    // Only HTTPS, also after a redirect.
    let out = curl()
        .args([
            "-sS",
            "--fail",
            "--proto",
            "=https",
            "--connect-timeout",
            "20",
        ])
        .args(args)
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("{}", why.trim());
    }
    Ok(out.stdout)
}

/// A version newer than this one, if there is. Takes seconds.
pub fn look() -> anyhow::Result<Option<Version>> {
    // `latest` leads to the page of the release; nothing else is loaded.
    let latest = format!("{RELEASES}/latest");
    let to = run(&[
        "--head",
        "--max-time",
        "30",
        "-w",
        "\n%{redirect_url}",
        &latest,
    ])?;
    Ok(version_in(&String::from_utf8_lossy(&to)).filter(|v| *v > Version::current()))
}

/// From the last line of what `curl` said.
fn version_in(out: &str) -> Option<Version> {
    let url = out.lines().last()?.trim();
    Version::parse(url.strip_prefix(RELEASES)?.strip_prefix("/tag/v")?)
}

/// Whether [`install`] works on this system.
pub const CAN_INSTALL: bool = cfg!(any(windows, target_os = "macos"));

/// Every release is signed with the key that belongs to this one.
#[cfg(any(windows, target_os = "macos", test))]
const RELEASE_KEY: &[u8] = include_bytes!("../../../packaging/release.der");

/// Downloads `file` of `version` to `to`: only what the signed list of checksums names.
#[cfg(any(windows, target_os = "macos"))]
fn download(version: Version, file: &str, to: &std::path::Path) -> anyhow::Result<()> {
    let from = format!("{RELEASES}/download/v{version}");
    let sums = run(&["-L", "--max-time", "60", &format!("{from}/SHA256SUMS.txt")])?;
    let signature = format!("{from}/SHA256SUMS.txt.sig");
    let signature = run(&["-L", "--max-time", "60", &signature])?;
    anyhow::ensure!(
        teamsay_transport::auth::is_signed(RELEASE_KEY, &sums, &signature),
        "the release is not signed by TeamSay"
    );
    let path = to.to_string_lossy().into_owned();
    run(&[
        "-L",
        "--max-time",
        "900",
        "-o",
        &path,
        &format!("{from}/{file}"),
    ])?;
    if !checksum_matches(&String::from_utf8_lossy(&sums), file, &std::fs::read(to)?) {
        anyhow::bail!("the checksum does not match");
    }
    Ok(())
}

/// Downloads `version` and puts it in the place of the running program, which goes on
/// running until it is restarted. Takes as long as the download.
#[cfg(windows)]
pub fn install(version: Version) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let new = exe.with_extension("new");
    download(version, "TeamSay.exe", &new)
        .and_then(|()| swap(&exe, &new))
        .inspect_err(|_| drop(std::fs::remove_file(&new)))
}

#[cfg(target_os = "macos")]
pub fn install(version: Version) -> anyhow::Result<()> {
    let app = running_app()?;
    in_work_dir(&app, |work| {
        let image = work.join("TeamSay.dmg");
        download(version, "TeamSay-macos.dmg", &image)?;
        replace_app(&app, &image, work)
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn install(_version: Version) -> anyhow::Result<()> {
    anyhow::bail!("not on this system")
}

/// The `TeamSay.app` this program runs from.
#[cfg(target_os = "macos")]
fn running_app() -> anyhow::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    // TeamSay.app/Contents/MacOS/teamsay
    match exe.ancestors().nth(3) {
        // An app started where it was downloaded runs from a read-only copy.
        Some(app) if app.extension().is_some_and(|e| e == "app") => {
            anyhow::ensure!(
                !app.components()
                    .any(|c| c.as_os_str() == "AppTranslocation")
                    && !app.starts_with("/Volumes"),
                "move TeamSay to Applications first"
            );
            Ok(app.to_owned())
        }
        _ => anyhow::bail!("this is not TeamSay.app"),
    }
}

/// Runs `work` with a directory beside the app: on the same disk, so that moving is a
/// single step, and only there if the user may write there.
#[cfg(target_os = "macos")]
fn in_work_dir(
    app: &std::path::Path,
    work: impl FnOnce(&std::path::Path) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let dir = app.with_file_name(format!(".teamsay-update-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let done = work(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    done
}

/// Puts the app from the disk image `image` in the place of `app`.
#[cfg(target_os = "macos")]
fn replace_app(
    app: &std::path::Path,
    image: &std::path::Path,
    work: &std::path::Path,
) -> anyhow::Result<()> {
    use anyhow::Context as _;
    use std::ffi::OsStr;

    let tool = |program: &str, args: &[&OsStr]| -> anyhow::Result<()> {
        let out = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .output()?;
        let why = String::from_utf8_lossy(&out.stderr);
        anyhow::ensure!(out.status.success(), "{program}: {}", why.trim());
        Ok(())
    };
    let (mount, new, old) = (
        work.join("image"),
        work.join("new.app"),
        work.join("old.app"),
    );
    std::fs::create_dir(&mount)?;
    let attach = ["attach", "-nobrowse", "-readonly", "-quiet", "-mountpoint"];
    let mut attach: Vec<&OsStr> = attach.iter().map(OsStr::new).collect();
    attach.extend([mount.as_os_str(), image.as_os_str()]);
    tool("/usr/bin/hdiutil", &attach)?;
    let copied = tool(
        "/usr/bin/ditto",
        &[mount.join("TeamSay.app").as_os_str(), new.as_os_str()],
    );
    let detach = ["detach", "-force", "-quiet"].map(OsStr::new);
    let detached = tool(
        "/usr/bin/hdiutil",
        &[&detach[..], &[mount.as_os_str()]].concat(),
    );
    copied?;
    detached?;
    let verify = ["--verify", "--strict"].map(OsStr::new);
    tool(
        "/usr/bin/codesign",
        &[&verify[..], &[new.as_os_str()]].concat(),
    )?;

    // The running program keeps its files open, so they may be moved and removed.
    std::fs::rename(app, &old)?;
    std::fs::rename(&new, app)
        .inspect_err(|_| drop(std::fs::rename(&old, app)))
        .context("cannot put the new version in its place")
}

/// `sums` is what `sha256sum` prints.
#[cfg(any(windows, target_os = "macos", test))]
fn checksum_matches(sums: &str, file: &str, data: &[u8]) -> bool {
    use std::fmt::Write as _;
    let mut hex = String::new();
    for b in teamsay_transport::auth::sha256(data) {
        let _ = write!(hex, "{b:02x}");
    }
    sums.lines().any(|l| {
        l.split_once(' ')
            .is_some_and(|(sum, name)| sum == hex && name.trim_start_matches([' ', '*']) == file)
    })
}

/// Windows does not let a running program be overwritten, but it can be renamed.
#[cfg(any(windows, test))]
fn swap(exe: &std::path::Path, new: &std::path::Path) -> anyhow::Result<()> {
    let old = exe.with_extension("old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old)?;
    if let Err(e) = std::fs::rename(new, exe) {
        std::fs::rename(&old, exe)?;
        return Err(e.into());
    }
    Ok(())
}

/// Removes what [`install`] left behind.
pub fn clean_up() {
    if cfg!(windows)
        && let Ok(exe) = std::env::current_exe()
    {
        let old = exe.with_extension("old");
        if old.exists() {
            std::thread::spawn(move || remove_when_free(&old));
        }
    }
}

/// Right after an update the old program is still closing, and Windows does not remove a
/// program that runs.
fn remove_when_free(file: &std::path::Path) {
    for _ in 0..40 {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            _ => return,
        }
    }
}

/// Up to 0.7.1 the app had no Apple certificate and every version was another program to
/// macOS: the old permission to see the push-to-talk key only stands in the way of a new one.
/// From one signed version to the next the permission stays, so this goes away in 0.9.0.
#[cfg(target_os = "macos")]
pub fn forget_permission() {
    let _ = Command::new("/usr/bin/tccutil")
        .args(["reset", "Accessibility", "kg.novo.teamsay"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Starts the program again; this process has to end.
#[cfg(target_os = "macos")]
pub fn restart(args: &[String]) -> std::io::Result<()> {
    let app = running_app().map_err(std::io::Error::other)?;
    // Through the system, so that it is a program of its own, and when this one is gone.
    Command::new("/bin/sh")
        .args(["-c", "sleep 1; exec /usr/bin/open -n \"$0\" --args \"$@\""])
        .arg(app)
        .arg(UPDATED)
        .args(args)
        .spawn()
        .map(drop)
}

/// Starts the program again; this process has to end.
#[cfg(not(target_os = "macos"))]
pub fn restart(args: &[String]) -> std::io::Result<()> {
    Command::new(std::env::current_exe()?)
        .arg(UPDATED)
        .args(args)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_by_their_numbers() {
        let v = |s| Version::parse(s).unwrap();
        assert!(v("0.10.0") > v("0.9.9") && v("1.0.0") > v("0.10.0"));
        assert_eq!(v("0.3.0").to_string(), "0.3.0");
        for bad in ["", "1.2", "1.2.3.4", "1.2.x"] {
            assert_eq!(Version::parse(bad), None);
        }
        Version::current();
    }

    #[test]
    fn the_latest_version_is_read_from_the_redirect() {
        let page = "HTTP/1.1 302 Found\r\nServer: x\r\n\r\n\n";
        let at = |u: &str| version_in(&format!("{page}{u}"));
        assert_eq!(
            at("https://github.com/aloky/teamsay/releases/tag/v0.4.1"),
            Some(Version(0, 4, 1))
        );
        assert_eq!(at("https://elsewhere.org/releases/tag/v9.0.0"), None);
        assert_eq!(at(""), None);
    }

    /// Replaces the program it runs in, so run a copy of the test program:
    /// `COPY --ignored update::tests::live`.
    #[cfg(windows)]
    #[test]
    #[ignore = "downloads the latest release"]
    fn live() {
        let latest = format!("{RELEASES}/latest");
        let out = run(&["--head", "-w", "\n%{redirect_url}", &latest]).unwrap();
        let v = version_in(&String::from_utf8_lossy(&out)).expect("a release");
        assert!(install(Version(0, 0, 1)).is_err());
        let exe = std::env::current_exe().unwrap();
        let before = std::fs::read(&exe).unwrap();
        install(v).unwrap();
        assert_ne!(std::fs::read(&exe).unwrap(), before);
        assert_eq!(std::fs::read(exe.with_extension("old")).unwrap(), before);
        assert!(!exe.with_extension("new").exists());
        println!("{v} is in place");
    }

    /// `packaging/macos/smoke.sh` runs it with the image it has built.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs a disk image in TEAMSAY_DMG"]
    fn the_app_is_replaced_from_an_image() {
        let image = std::env::var("TEAMSAY_DMG").unwrap();
        let image = std::path::Path::new(&image);
        let dir = std::env::temp_dir().join(format!("teamsay-app-{}", std::process::id()));
        let app = dir.join("TeamSay.app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("old"), "").unwrap();
        let bad = in_work_dir(&app, |w| replace_app(&app, &dir.join("missing.dmg"), w));
        assert!(bad.is_err() && app.join("old").exists());
        in_work_dir(&app, |w| replace_app(&app, image, w)).unwrap();
        assert!(!app.join("old").exists() && app.join("Contents/MacOS/teamsay").exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn the_old_program_is_removed_once_it_has_closed() {
        let old = std::env::temp_dir().join(format!("teamsay-old-{}.exe", std::process::id()));
        let root = std::env::var("SystemRoot").unwrap();
        std::fs::copy(format!(r"{root}\System32\ping.exe"), &old).unwrap();
        let mut running = Command::new(&old)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        assert!(std::fs::remove_file(&old).is_err());
        let file = old.clone();
        let removing = std::thread::spawn(move || remove_when_free(&file));
        std::thread::sleep(std::time::Duration::from_millis(600));
        assert!(old.exists());
        running.kill().unwrap();
        running.wait().unwrap();
        removing.join().unwrap();
        assert!(!old.exists());
    }

    #[test]
    fn a_download_is_checked_and_takes_the_place_of_the_program() {
        // SHA-256 of "new".
        let sums =
            "11507a0e2f5e69d5dfa40a62a1bd7b6ee57e6bcd85c67c9b8431b36fff21c437  TeamSay.exe\n";
        assert!(checksum_matches(sums, "TeamSay.exe", b"new"));
        assert!(!checksum_matches(sums, "TeamSay.exe", b"other"));
        assert!(!checksum_matches(sums, "Other.exe", b"new"));

        let dir = std::env::temp_dir().join(format!("teamsay-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (exe, new) = (dir.join("t.exe"), dir.join("t.new"));
        std::fs::write(&exe, "old").unwrap();
        std::fs::write(&new, "new").unwrap();
        swap(&exe, &new).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        // Without a new one the program stays.
        assert!(swap(&exe, &new).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_the_key_of_the_releases_signs() {
        // openssl dgst -sha256 -sign release.key, of "signed\n"
        let signature = [
            0x30, 0x45, 0x02, 0x20, 0x3b, 0x41, 0xe8, 0x80, 0xf7, 0xdd, 0x10, 0x5d, 0x1f, 0x1d,
            0x56, 0xb3, 0x92, 0xf9, 0xff, 0x29, 0x06, 0x87, 0xbe, 0xb5, 0x06, 0x34, 0xc8, 0x1b,
            0xdd, 0x31, 0x58, 0x6c, 0xc7, 0xea, 0xbc, 0xcf, 0x02, 0x21, 0x00, 0x94, 0x3a, 0x9a,
            0x76, 0x07, 0x6e, 0x08, 0x43, 0x14, 0xe6, 0x5b, 0x47, 0xc0, 0x33, 0x3b, 0x29, 0x5b,
            0x62, 0x01, 0x09, 0x7b, 0x40, 0x79, 0x7b, 0x4d, 0xa3, 0x2f, 0x24, 0x1c, 0x11, 0xd5,
            0x34,
        ];
        let ok = |data: &[u8], signature: &[u8]| {
            teamsay_transport::auth::is_signed(RELEASE_KEY, data, signature)
        };
        assert!(ok(b"signed\n", &signature));
        assert!(!ok(b"changed\n", &signature));
        assert!(!ok(b"signed\n", b""));
        assert!(!ok(b"signed\n", &signature[1..]));
    }
}
