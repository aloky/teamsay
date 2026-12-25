//! One instance per user: starting TeamSay again opens the running one's window.
//!
//! Windows: a named pipe `\\.\pipe\teamsay-<user>`. The first instance listens; a
//! later one connects, sends `open` or an invite link and exits. A foreign client of the
//! pipe can at most bring the window up and have it ask whether to join a server.

/// Longer messages are not read to the end and mean nothing then.
#[cfg(windows)]
const LONGEST: usize = 1024;

/// `true` if this is the only instance; `on_open` then runs whenever another start
/// asks for the window, with the link it was started with. `false` if another instance
/// was found and told to open. `replacing`: the other one is about to end, wait for it.
#[cfg(windows)]
pub fn claim(
    rt: &tokio::runtime::Runtime,
    link: Option<&str>,
    replacing: bool,
    on_open: impl Fn(Option<String>) + Send + Sync + 'static,
) -> bool {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};

    let user: String = std::env::var("USERNAME")
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let name = format!(r"\\.\pipe\teamsay-{user}");

    if replacing {
        for _ in 0..100 {
            // Looking does not disturb it: nothing is written.
            let there = rt.block_on(async { ClientOptions::new().open(&name).is_ok() });
            if !there {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    let message = link.filter(|l| l.len() < LONGEST).unwrap_or("open");
    let told = rt.block_on(async {
        match ClientOptions::new().open(&name) {
            Ok(mut c) => c.write_all(message.as_bytes()).await.is_ok(),
            Err(_) => false,
        }
    });
    if told {
        return false;
    }
    let first = rt.block_on(async { ServerOptions::new().first_pipe_instance(true).create(&name) });
    let Ok(mut server) = first else {
        // Someone else owns the name; run anyway rather than not at all.
        return true;
    };
    rt.spawn(async move {
        loop {
            if server.connect().await.is_ok() {
                let mut buf = [0u8; LONGEST];
                match server.read(&mut buf).await.map(|n| &buf[..n]) {
                    Ok(b"open") => on_open(None),
                    Ok(m) if m.starts_with(crate::invite::SCHEME.as_bytes()) => {
                        on_open(Some(String::from_utf8_lossy(m).into_owned()));
                    }
                    _ => {}
                }
            }
            match ServerOptions::new().create(&name) {
                Ok(next) => server = next,
                Err(_) => return,
            }
        }
    });
    true
}

#[cfg(not(windows))]
pub fn claim(
    _rt: &tokio::runtime::Runtime,
    _link: Option<&str>,
    _replacing: bool,
    _on_open: impl Fn(Option<String>) + Send + Sync + 'static,
) -> bool {
    true
}
