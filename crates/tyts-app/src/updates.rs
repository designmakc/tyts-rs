//! A daily metadata request. Only a click can fetch a package or request a restart.
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use slint::{Timer, TimerMode};
use tyts_core::{DownloadError, Lang, Update, check_update, fetch, write_whole};

use crate::jobs::Quits;
use crate::window::say;
use crate::{App, GeneralView, Phase, later};

const DAY: i64 = 86400;

#[derive(Default)]
pub struct Updates {
    timer: Timer,
    status: Status,
}

#[derive(Default)]
enum Status {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Update),
    Downloading(u64),
    Ready(Package),
    Restart(Package),
    Failed(&'static str),
}

pub struct Package {
    file: PathBuf,
    release: Update,
}

// Separate from settings: restoring a backup must not reset the clock.
fn due(path: &Path, now: i64) -> bool {
    let mut stamp = String::new();
    let last = std::fs::File::open(path)
        .and_then(|file| file.take(32).read_to_string(&mut stamp))
        .ok()
        .and_then(|_| stamp.parse::<i64>().ok());
    last.is_none_or(|last| last > now || now.saturating_sub(last) >= DAY)
}

fn stamp(path: &Path, now: i64) -> io::Result<()> {
    write_whole(path, now.to_string().as_bytes())
}

fn message(error: DownloadError) -> &'static str {
    match error {
        DownloadError::Offline | DownloadError::Refused(_) => "update.offline",
        DownloadError::NotWhole => "update.invalid",
        DownloadError::Disk(_) | DownloadError::NoSpace => "update.disk",
        DownloadError::Cancelled => "update.failed",
    }
}

impl Updates {
    pub fn stay(&mut self) {
        if matches!(self.status, Status::Restart(_))
            && let Status::Restart(package) = std::mem::take(&mut self.status)
        {
            self.status = Status::Ready(package);
        }
    }

    fn checked(&mut self, automatic: bool, result: Result<Option<Update>, DownloadError>) {
        self.status = match result {
            Ok(Some(release)) => Status::Available(release),
            _ if automatic => Status::Idle,
            Ok(None) => Status::Current,
            Err(e) => Status::Failed(message(e)),
        };
    }

    pub fn dismiss(&mut self) {
        if matches!(self.status, Status::Available(_) | Status::Ready(_)) {
            self.status = Status::Idle;
        }
    }

    pub fn show(&self, page: &GeneralView<'_>, lang: Lang) {
        let text = |key| say(key, lang);
        let mut action = String::new();
        let status = match &self.status {
            Status::Idle => String::new(),
            Status::Checking => text("update.checking"),
            Status::Current => text("update.current"),
            Status::Failed(key) => text(key),
            Status::Available(update) => {
                action = text(if cfg!(windows) {
                    "update.install"
                } else {
                    "update.mac"
                });
                text("update.available")
                    .replace("{version}", &update.version)
                    .replace("{size}", &update.file.size.div_ceil(1_000_000).to_string())
            }
            Status::Downloading(percent) => {
                text("update.progress").replace("{percent}", &percent.to_string())
            }
            Status::Ready(_) => {
                action = text("update.restart");
                text("update.busy")
            }
            Status::Restart(_) => text("update.restart"),
        };
        page.set_update_status(status.into());
        page.set_update_error(matches!(self.status, Status::Failed(_)));
        page.set_update_action(action.into());
        page.set_updating(matches!(
            self.status,
            Status::Checking | Status::Downloading(_) | Status::Restart(_)
        ));
    }
}

impl App {
    pub fn schedule_updates(&self) {
        if !tyts_platform::installed() {
            return;
        }
        Timer::single_shot(Duration::from_secs(5), || {
            later(|app| app.check_updates(true))
        });
        // Also for a computer that sleeps at the time of the next check.
        self.general
            .updates
            .timer
            .start(TimerMode::Repeated, Duration::from_secs(900), || {
                later(|app| app.check_updates(true));
            });
    }

    pub fn check_updates(&mut self, automatic: bool) {
        if self.quits_now()
            || !matches!(
                self.general.updates.status,
                Status::Idle | Status::Current | Status::Failed(_)
            )
        {
            return;
        }
        let path = self.state.file().map(|p| p.with_file_name("update-check"));
        let now = Timestamp::now().as_second();
        if automatic
            && (!self.state.settings.auto_updates || !path.as_ref().is_some_and(|p| due(p, now)))
        {
            return;
        }
        self.general.updates.status = Status::Checking;
        self.show();
        self.aside(Box::new(move || {
            // Record attempts too: an offline computer does not retry on every start.
            let saved = path.is_some_and(|p| stamp(&p, now).is_ok());
            let result = if saved || !automatic {
                check_update()
            } else {
                Ok(None)
            };
            Box::new(move |app| {
                if automatic && !app.state.settings.auto_updates {
                    app.general.updates.status = Status::Idle;
                    return app.show();
                }
                app.general.updates.checked(automatic, result);
                if automatic
                    && matches!(app.general.updates.status, Status::Available(_))
                    && app.window.is_none()
                    && app.can_restart()
                {
                    app.open_window();
                }
                app.show();
            })
        }));
    }

    pub fn can_restart(&self) -> bool {
        self.jobs.quits == Quits::No
            && !self.quits_now()
            && self.jobs.going.is_none()
            && !self.general.busy_for_update()
            && self.unsaved() == 0
            && self.state.dictation.phase() == Phase::Idle
            && !self.calling.caller.busy()
            && !self.calls.page.is_busy()
            && self.calls.page.transcribed().is_none()
            && !self.translation.translating.busy_for_update()
    }

    pub fn install_update(&mut self) {
        if self.quits_now() {
            return;
        }
        if matches!(self.general.updates.status, Status::Ready(_)) {
            if self.can_restart()
                && let Status::Ready(package) = std::mem::take(&mut self.general.updates.status)
            {
                self.general.updates.status = Status::Restart(package);
                self.ask_quit();
            }
            return;
        }
        let Status::Available(release) = &self.general.updates.status else {
            return;
        };
        if !tyts_platform::installed() {
            self.general.updates.status = Status::Failed("update.source");
            return;
        }
        let Some(file) = tyts_platform::update_file() else {
            self.general.updates.status = Status::Failed("update.disk");
            return;
        };
        let release = release.clone();
        self.general.updates.status = Status::Downloading(0);
        self.aside(Box::new(move || {
            let mut last = 0;
            let result = fetch(&release.file, &file, |got| {
                let percent = got * 100 / release.file.size;
                if percent != last {
                    last = percent;
                    later(move |app| {
                        if let Status::Downloading(n) = &mut app.general.updates.status {
                            *n = percent;
                            app.show();
                        }
                    });
                }
                true
            });
            Box::new(move |app| {
                match result {
                    Ok(()) => {
                        app.general.updates.status = Status::Ready(Package { file, release });
                        // The person may have started dictating or closed the window meanwhile.
                        if app
                            .window
                            .as_ref()
                            .is_some_and(|ui| ui.get_page() == crate::Page::General)
                        {
                            app.install_update();
                        }
                    }
                    Err(e) => app.general.updates.status = Status::Failed(message(e)),
                }
                app.show();
            })
        }));
    }

    /// The event loop has actually ended. A normal Quit never installs a waiting download.
    pub fn pending_update(&mut self) -> Option<(Package, Lang)> {
        match std::mem::take(&mut self.general.updates.status) {
            Status::Restart(package) if self.jobs.quits == Quits::Now => {
                Some((package, self.state.settings.ui_language))
            }
            _ => None,
        }
    }
}

/// After the event loop, with the hook gone and the files closed.
pub fn apply(package: Package, lang: Lang) {
    if tyts_platform::install_update(&package.file, &package.release).is_err() {
        rfd::MessageDialog::new()
            .set_title("Tyts RS")
            .set_description(say("update.failed", lang))
            .set_level(rfd::MessageLevel::Error)
            .show();
    }
}

#[cfg(test)]
pub(crate) mod tests;
