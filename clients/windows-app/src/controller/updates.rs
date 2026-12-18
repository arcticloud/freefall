//! Built-in updates, the controller's part (the rules are in `crate::update`).
//!
//! "Check for updates" (Settings > About, the tray) and the automatic daily
//! check ask the brain; a verified newer release is downloaded into the
//! private updates folder; the panel then says it is ready, with Restart. It
//! installs when the person quits, or at once on Restart. Heffy never quits
//! or restarts by itself, and never installs while the agent acts.

use std::path::PathBuf;
use std::time::Instant;

use super::{Controller, Effect, applog::log, now_unix};
use crate::contracts::{UiAction, UpdateView};
use crate::update::{self, Offer, Outcome, Staged, UpdateMsg, UpdateReq};

/// This app's version: what an update must be strictly newer than.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Idle,
    Checking,
    Downloading(f64),
    Ready,
    Installing,
}

#[derive(Debug, Default)]
pub(super) struct Updates {
    phase: Phase,
    /// The verified download waiting to be installed.
    staged: Option<Staged>,
    /// The release being downloaded.
    offer: Option<Offer>,
    /// The person asked for this check (its answer is shown, never quiet).
    asked: bool,
    started: Option<Instant>,
    last_check: f64,
    message: String,
    error: bool,
    /// The first-check notice is on screen until its buttons are used.
    notice_open: bool,
    dir: PathBuf,
}

impl Controller {
    /// At launch: what the updates folder holds, and when the last check was.
    pub(super) fn updates_start(&mut self) {
        self.upd.dir = update::updates_dir(&self.ports.local_dir);
        self.upd.started = Some(Instant::now());
        self.upd.last_check = update::read_last_check(&self.upd.dir);
        if self.ports.updates.can_install()
            && let Some(s) = update::startup(&self.upd.dir, CURRENT)
        {
            log(&format!(
                "update: Heffy {} is downloaded and waits to be installed",
                s.version
            ));
            self.upd.staged = Some(s);
            self.upd.phase = Phase::Ready;
        }
    }

    /// Tests: Heffy started this long ago.
    #[cfg(test)]
    pub fn updates_started_ago(&mut self, d: std::time::Duration) {
        self.upd.started = Instant::now().checked_sub(d);
    }

    /// Each pass: the automatic check, once a day, when it is on.
    pub(super) fn updates_tick(&mut self) {
        let waited = self
            .upd
            .started
            .is_some_and(|t| t.elapsed() >= update::FIRST_CHECK_AFTER);
        if waited
            && self.upd.phase == Phase::Idle
            && self.ports.updates.can_install()
            && self.settings.onboarded
            && update::due(self.settings.update_auto, self.upd.last_check, now_unix())
        {
            log("update: the daily check");
            self.check_updates(false);
        }
    }

    fn check_updates(&mut self, asked: bool) {
        match self.upd.phase {
            Phase::Idle => {}
            Phase::Ready if asked => {
                self.upd.message.clear();
                return;
            }
            _ => return,
        }
        self.upd.asked = asked;
        self.upd.phase = Phase::Checking;
        self.upd.message.clear();
        self.upd.error = false;
        // The time is kept before the answer, so a check that keeps failing
        // still asks GitHub only once a day.
        self.upd.last_check = now_unix();
        if update::prepare_dir(&self.upd.dir).is_ok() {
            update::write_last_check(&self.upd.dir, self.upd.last_check);
        }
        self.ports.updates.send(UpdateReq::Check {
            current: CURRENT.into(),
        });
    }

    pub(super) fn on_update(&mut self, m: UpdateMsg) {
        match m {
            UpdateMsg::Checked(o) if self.upd.phase == Phase::Checking => self.checked(o),
            UpdateMsg::Progress(p) => {
                if matches!(self.upd.phase, Phase::Downloading(_)) {
                    self.upd.phase = Phase::Downloading(p);
                }
            }
            UpdateMsg::Downloaded(o) if matches!(self.upd.phase, Phase::Downloading(_)) => self.downloaded(o),
            _ => {}
        }
    }

    fn checked(&mut self, o: Outcome) {
        self.upd.phase = Phase::Idle;
        match o {
            Outcome::Available(offer) => {
                log(&format!("update: Heffy {} is available", offer.version));
                if !self.ports.updates.can_install() {
                    self.upd.message = format!("Heffy {} is out. Get it from the releases page.", offer.version);
                    return;
                }
                if let Err(e) = update::prepare_dir(&self.upd.dir) {
                    return self.update_failed(e);
                }
                self.upd.phase = Phase::Downloading(0.0);
                self.ports.updates.send(UpdateReq::Download {
                    current: CURRENT.into(),
                    dir: self.upd.dir.clone(),
                });
                self.upd.offer = Some(offer);
            }
            Outcome::UpToDate(m) | Outcome::NoBuild(m) | Outcome::NoKey(m) => {
                log("update: nothing to install");
                self.upd.message = m;
            }
            Outcome::Failed(m) => self.update_failed(m),
            Outcome::Downloaded(_) => self.update_failed(update::UNREADABLE.into()),
        }
    }

    fn downloaded(&mut self, o: Outcome) {
        self.upd.phase = Phase::Idle;
        let offer = match o {
            Outcome::Downloaded(offer) => offer,
            Outcome::Failed(m) => return self.update_failed(m),
            _ => return self.update_failed(update::UNREADABLE.into()),
        };
        // The file the brain names must be the one in our folder, and the
        // release the one this check offered.
        let expected = self.upd.dir.join(&offer.name);
        let same = self
            .upd
            .offer
            .as_ref()
            .is_some_and(|w| w.sha256 == offer.sha256 && w.size == offer.size && w.version == offer.version);
        if !same
            || offer.path.as_deref().map(|p| p.to_string_lossy().to_lowercase())
                != Some(expected.to_string_lossy().to_lowercase())
        {
            let _ = std::fs::remove_file(&expected);
            return self.update_failed(update::UNREADABLE.into());
        }
        let staged = Staged::of(&offer);
        if let Err(e) = update::save_staged(&self.upd.dir, &staged) {
            return self.update_failed(e);
        }
        update::clean(&self.upd.dir, Some(&staged));
        log(&format!("update: Heffy {} is downloaded and verified", staged.version));
        self.upd.offer = None;
        self.upd.staged = Some(staged);
        self.upd.phase = Phase::Ready;
        self.upd.message.clear();
        self.upd.error = false;
    }

    fn update_failed(&mut self, why: String) {
        log("update: the check or download failed");
        self.upd.phase = Phase::Idle;
        self.upd.offer = None;
        self.upd.message = why;
        self.upd.error = true;
    }

    pub(super) fn on_update_action(&mut self, a: UiAction) {
        match a {
            UiAction::CheckUpdates => self.check_updates(true),
            UiAction::RestartToUpdate => self.restart_to_update(),
            UiAction::UpdateNoticeShown => {
                // Showing the notice is the moment automatic updates start,
                // unless the person turns them off on it (or in Settings).
                if self.settings.update_auto.is_none() && self.update_notice_due() {
                    log("update: the first-check notice was shown; automatic updates are on");
                    self.settings.update_auto = Some(true);
                    self.upd.notice_open = true;
                    self.persist();
                }
            }
            UiAction::UpdateNotice { keep } => {
                self.upd.notice_open = false;
                let want = Some(keep);
                if self.settings.update_auto != want {
                    log(if keep {
                        "update: automatic updates kept on"
                    } else {
                        "update: automatic updates turned off"
                    });
                    self.settings.update_auto = want;
                    self.persist();
                }
            }
            _ => {}
        }
    }

    /// The notice goes to an installed copy that finished onboarding and has
    /// not decided yet.
    fn update_notice_due(&self) -> bool {
        self.ports.updates.can_install() && self.settings.onboarded && self.settings.update_auto.is_none()
    }

    /// Restart: never while the agent acts. The waiter is started now (it
    /// checks the installer before anything runs), then Heffy quits.
    fn restart_to_update(&mut self) {
        let Some(s) = self.upd.staged.clone().filter(|_| self.upd.phase == Phase::Ready) else {
            return;
        };
        if self.busy() {
            log("update: restart refused while a task runs");
            self.notice(update::STOP_TASK_FIRST);
            return;
        }
        match self.ports.updates.launch(&self.upd.dir, &s, true) {
            Ok(()) => {
                log(&format!("update: installing Heffy {} and opening it again", s.version));
                self.upd.phase = Phase::Installing;
                self.shutdown();
                self.quit = true;
                self.effects.push(Effect::Quit);
            }
            Err(e) => {
                log("update: the installer could not be started");
                self.upd.staged = None;
                self.upd.phase = Phase::Idle;
                update::clean(&self.upd.dir, None);
                self.upd.message = e;
                self.upd.error = true;
            }
        }
    }

    /// Quit with a downloaded update: it installs now (Windows asks first).
    pub(super) fn update_on_quit(&mut self) {
        if self.upd.phase != Phase::Ready {
            return;
        }
        let Some(s) = self.upd.staged.clone() else { return };
        match self.ports.updates.launch(&self.upd.dir, &s, false) {
            Ok(()) => {
                log(&format!("update: installing Heffy {} after quitting", s.version));
                self.upd.phase = Phase::Installing;
            }
            Err(_) => log("update: the installer could not be started at quit"),
        }
    }

    pub(super) fn update_view(&self) -> UpdateView {
        let u = &self.upd;
        let (phase, progress) = match u.phase {
            Phase::Idle => ("idle", None),
            Phase::Checking => ("checking", None),
            Phase::Downloading(p) => ("downloading", Some(p)),
            Phase::Ready => ("ready", None),
            Phase::Installing => ("installing", None),
        };
        let (version, size, notes) = match (&u.staged, &u.offer) {
            (Some(s), _) if matches!(u.phase, Phase::Ready | Phase::Installing) => {
                (s.version.clone(), s.size, s.notes_url.clone())
            }
            (_, Some(o)) => (o.version.clone(), o.size, o.notes_url.clone()),
            _ => (String::new(), 0, String::new()),
        };
        UpdateView {
            phase: phase.into(),
            version,
            size,
            progress,
            message: u.message.clone(),
            error: u.error,
            last_check: u.last_check,
            notes_url: notes,
            releases_url: update::RELEASES_URL.into(),
            notice: u.notice_open || self.update_notice_due(),
            can_install: self.ports.updates.can_install(),
        }
    }
}
