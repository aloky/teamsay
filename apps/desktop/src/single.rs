//! One instance per user: starting Team Say again opens the running one's window.
//!
//! Windows: a named pipe `\\.\pipe\teamsay-<user>`. The first instance listens; a
//! later one connects, sends `open` and exits. Only that one command exists, so a
//! foreign client of the pipe can at most bring the window up.

/// `true` if this is the only instance; `on_open` then runs whenever another start
/// asks for the window. `false` if another instance was found and told to open.
#[cfg(windows)]
pub fn claim(rt: &tokio::runtime::Runtime, on_open: impl Fn() + Send + Sync + 'static) -> bool {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};

    let user: String = std::env::var("USERNAME")
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let name = format!(r"\\.\pipe\teamsay-{user}");

    let told = rt.block_on(async {
        match ClientOptions::new().open(&name) {
            Ok(mut c) => c.write_all(b"open").await.is_ok(),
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
                let mut buf = [0u8; 8];
                if let Ok(n) = server.read(&mut buf).await
                    && &buf[..n] == b"open"
                {
                    on_open();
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
pub fn claim(_rt: &tokio::runtime::Runtime, _on_open: impl Fn() + Send + Sync + 'static) -> bool {
    true
}
