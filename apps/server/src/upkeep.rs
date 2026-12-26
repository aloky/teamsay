//! Updates at the owner's request (ADR-0024).
//!
//! The server runs without the right to replace itself. It leaves a file, and a service of
//! the system does the work: `packaging/update.sh`. That service knows by itself where the
//! releases are, so the file is all the server can say.

use std::path::PathBuf;
use std::time::Duration;

use teamsay_protocol::control::upkeep::About;

/// Set in `teamsay.service`.
const REQUEST: &str = "TEAMSAY_UPDATE_REQUEST";
const STATUS: &str = "TEAMSAY_UPDATE_STATUS";
/// Longer than the service may take: after that it was cut short.
const LONGEST: Duration = Duration::from_secs(20 * 60);

/// Empty: this server cannot update itself.
#[derive(Debug, Clone, Default)]
pub struct Upkeep {
    /// Created to ask for an update.
    pub request: PathBuf,
    /// Written by the service: `running`, `ok` or `failed`, then why in the next line.
    pub status: PathBuf,
}

impl Upkeep {
    pub fn from_env() -> Self {
        let path = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .unwrap_or_default()
        };
        Self {
            request: path(REQUEST),
            status: path(STATUS),
        }
    }

    pub fn about(&self) -> About {
        let mut about = About {
            version: env!("CARGO_PKG_VERSION").into(),
            ..About::default()
        };
        // The installer writes the first status: without it nobody waits for requests.
        let Ok(status) = std::fs::read_to_string(&self.status) else {
            return about;
        };
        about.can_update = !self.request.as_os_str().is_empty();
        let mut lines = status.lines();
        let state = lines.next().unwrap_or_default();
        let recent = |path: &PathBuf| {
            let changed = std::fs::metadata(path).and_then(|m| m.modified());
            // The clock may have been set back.
            changed.is_ok_and(|t| t.elapsed().unwrap_or_default() < LONGEST)
        };
        about.busy = recent(&self.request) || (state == "running" && recent(&self.status));
        if !about.busy && state != "ok" {
            let why = lines.next().unwrap_or_default().trim();
            about.problem = if state == "failed" && !why.is_empty() {
                why.chars().take(300).collect()
            } else {
                "the update was interrupted".into()
            };
        }
        about
    }

    pub fn update(&self) -> About {
        let mut about = self.about();
        if about.can_update && !about.busy {
            match std::fs::write(&self.request, "") {
                Ok(()) => {
                    about.busy = true;
                    about.problem.clear();
                }
                Err(e) => about.problem = e.to_string(),
            }
        }
        about
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_is_asked_for_with_a_file_and_reported_in_another() {
        assert!(!Upkeep::default().about().can_update);
        assert!(!Upkeep::default().update().busy);

        let dir = std::env::temp_dir().join(format!("teamsay-upkeep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let u = Upkeep {
            request: dir.join("request"),
            status: dir.join("status"),
        };
        // Nobody would hear the request.
        assert!(!u.about().can_update);

        std::fs::write(&u.status, "ok\n").unwrap();
        let about = u.about();
        assert!(about.can_update && !about.busy && about.problem.is_empty());
        assert!(u.update().busy && u.request.exists());

        std::fs::remove_file(&u.request).unwrap();
        std::fs::write(&u.status, "running\n").unwrap();
        assert!(u.about().busy);
        std::fs::write(&u.status, "failed\nno network\n").unwrap();
        let about = u.about();
        assert!(!about.busy && about.problem == "no network");
        assert!(u.update().busy);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
