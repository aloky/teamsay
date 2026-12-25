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

    fn parse(s: &str) -> Option<Self> {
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

/// Downloads `version` and puts it in the place of the running program, which goes on
/// running until it is restarted. Takes as long as the download.
#[cfg(windows)]
pub fn install(version: Version) -> anyhow::Result<()> {
    const FILE: &str = "TeamSay.exe";
    let exe = std::env::current_exe()?;
    let new = exe.with_extension("new");
    let from = format!("{RELEASES}/download/v{version}");
    let load = || -> anyhow::Result<()> {
        let sums = run(&["-L", "--max-time", "60", &format!("{from}/SHA256SUMS.txt")])?;
        let sums = String::from_utf8_lossy(&sums).into_owned();
        let path = new.to_string_lossy().into_owned();
        run(&[
            "-L",
            "--max-time",
            "900",
            "-o",
            &path,
            &format!("{from}/{FILE}"),
        ])?;
        if !checksum_matches(&sums, FILE, &std::fs::read(&new)?) {
            anyhow::bail!("the checksum does not match");
        }
        swap(&exe, &new)
    };
    load().inspect_err(|_| drop(std::fs::remove_file(&new)))
}

#[cfg(not(windows))]
pub fn install(_version: Version) -> anyhow::Result<()> {
    anyhow::bail!("only on Windows")
}

/// `sums` is what `sha256sum` prints.
#[cfg(any(windows, test))]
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
        let _ = std::fs::remove_file(exe.with_extension("old"));
    }
}

/// Starts the program again; this process has to end.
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
}
