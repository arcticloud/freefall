//! Built-in updates, the controller's part (the rules are in `crate::update`).
//!
//! "Check for updates" (Settings > About, the tray) and the automatic daily
//! check ask the brain; a verified newer release is downloaded into the
//! private updates folder with its signed manifest; the panel then says it
//! is ready, with Restart. After a restart the kept download is verified
//! again before it is offered. It installs when the person quits, or at once
//! on Restart. Heffy never quits or restarts by itself, never installs while
//! the agent acts, and does nothing about updates while it runs as
//! administrator.

use std::path::PathBuf;
use std::time::Instant;

use super::{Controller, Effect, applog::log, now_unix};
use crate::contracts::{UiAction, UpdateView};
use crate::update::retry::{self, ErrorClass, Stage};
use crate::update::{self, Folder, Offer, Outcome, Staged, UpdateMsg, UpdateReq};

/// Writes one stage's result to `%LOCALAPPDATA%\Heffy\update-result.json`.
fn record_stage(local: &std::path::Path, stage: Stage, version: &str, _started: f64, outcome: Result<&str, &str>) {
    let (ok, message) = match outcome {
        Ok(m) => (true, m),
        Err(m) => (false, m),
    };
    let class = if ok {
        String::new()
    } else {
        retry::classify(message).as_str().to_string()
    };
    let attempt = retry::Attempt {
        stage: stage.as_str(),
        attempt: 1,
        error_class: &class,
        ok,
        message: message.to_string(),
        current: CURRENT.to_string(),
        version: version.to_string(),
        at: now_unix(),
    };
    if let Err(e) = retry::record_update_result(local, &attempt) {
        log(&format!("update: could not write the result file ({e})"));
    }
}

/// This app's version: what an update must be strictly newer than.
pub const CURRENT: &str = update::CURRENT;

#[derive(Clone, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Idle,
    Checking,
    Downloading(f64),
    /// A download kept from before is being verified again.
    Verifying,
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
    /// The running check or download began while an update was waiting: if it
    /// finds nothing newer, or fails, that one is offered again.
    resume: bool,
    /// The person declined Windows' prompt for the staged version: quitting
    /// no longer installs it, Restart still does.
    declined: bool,
    /// `%LOCALAPPDATA%\Heffy` (the updates folder is inside).
    local: PathBuf,
    /// When the running stage started (Unix seconds) and which version it is for.
    result_started: f64,
    result_version: String,
}

impl Controller {
    /// At launch: when the last check was, and a download kept from before,
    /// which is offered only after the brain verifies it again.
    pub(super) fn updates_start(&mut self) {
        self.upd.local = self.ports.local_dir.clone();
        self.upd.started = Some(Instant::now());
        if self.ports.updates.elevated() {
            log("update: Heffy runs as administrator; updates are off");
            return;
        }
        let Ok(Some(f)) = Folder::open(&self.upd.local, false) else {
            return;
        };
        self.upd.last_check = update::read_last_check(&f);
        if !self.ports.updates.can_install() {
            return;
        }
        match update::kept_version(&f) {
            Some(v) if update::is_newer(&v, CURRENT) => {
                log(&format!("update: checking the downloaded Heffy {v} again"));
                self.upd.phase = Phase::Verifying;
                self.upd.result_started = now_unix();
                self.upd.result_version = v.clone();
                self.ports.updates.send(UpdateReq::Verify {
                    current: CURRENT.into(),
                    local: self.upd.local.clone(),
                });
            }
            // Installed already, or nothing usable: the folder is emptied.
            _ => f.clean(&[]),
        }
    }

    /// Tests: the last check was at `t` (unix seconds).
    #[cfg(test)]
    pub fn set_last_update_check_for_test(&mut self, t: f64) {
        self.upd.last_check = t;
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
            && matches!(self.upd.phase, Phase::Idle | Phase::Ready)
            && self.ports.updates.can_install()
            && !self.ports.updates.elevated()
            && self.settings.onboarded
            && update::due(self.settings.update_auto, self.upd.last_check, now_unix())
        {
            log("update: the daily check");
            self.check_updates(false);
        }
    }

    fn check_updates(&mut self, asked: bool) {
        if self.ports.updates.elevated() {
            self.upd.message = update::ADMIN.into();
            self.upd.error = false;
            return;
        }
        // While an update waits the check still runs: a person who put off
        // 0.3.0 must be able to get the 0.3.1 that fixes something.
        match self.upd.phase {
            Phase::Idle | Phase::Ready => {}
            _ => return,
        }
        self.upd.resume = self.upd.phase == Phase::Ready && self.upd.staged.is_some();
        self.upd.asked = asked;
        self.upd.phase = Phase::Checking;
        self.upd.message.clear();
        self.upd.error = false;
        self.upd.result_started = now_unix();
        self.upd.result_version.clear();
        // The time is kept before the answer, so a check that keeps failing
        // still asks GitHub only once a day.
        self.upd.last_check = now_unix();
        if self.ports.updates.can_install()
            && let Ok(Some(f)) = Folder::open(&self.upd.local, true)
        {
            update::write_last_check(&f, self.upd.last_check);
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
            UpdateMsg::Verified(o) if self.upd.phase == Phase::Verifying => self.reverified(o),
            _ => {}
        }
    }

    fn checked(&mut self, o: Outcome) {
        // What the person is back to if nothing newer turns up.
        let waiting = std::mem::take(&mut self.upd.resume);
        let back = if waiting { Phase::Ready } else { Phase::Idle };
        self.upd.phase = back.clone();
        let started = self.upd.result_started;
        let local = self.upd.local.clone();
        match o {
            Outcome::Available(offer) => {
                log(&format!("update: Heffy {} is available", offer.version));
                let said = format!("Heffy {} is available.", offer.version);
                record_stage(&local, Stage::Check, &offer.version, started, Ok(&said));
                if !self.ports.updates.can_install() {
                    self.upd.message = format!("Heffy {} is out. Get it from the releases page.", offer.version);
                    return;
                }
                if waiting
                    && self
                        .upd
                        .staged
                        .as_ref()
                        .is_some_and(|s| !update::is_newer(&offer.version, &s.version))
                {
                    log("update: nothing newer than the one waiting");
                    return;
                }
                if let Err(e) = Folder::open(&self.upd.local, true) {
                    return self.check_failed(e, back);
                }
                self.upd.resume = waiting;
                self.upd.phase = Phase::Downloading(0.0);
                self.upd.result_started = now_unix();
                self.upd.result_version = offer.version.clone();
                self.ports.updates.send(UpdateReq::Download {
                    current: CURRENT.into(),
                    local: self.upd.local.clone(),
                });
                self.upd.offer = Some(offer);
            }
            Outcome::UpToDate(m) | Outcome::NoBuild(m) | Outcome::NoKey(m) => {
                log("update: nothing to install");
                record_stage(&local, Stage::Check, "", started, Ok(&m));
                self.upd.message = m;
            }
            Outcome::Failed(m) => {
                record_stage(&local, Stage::Check, "", started, Err(&m));
                self.check_failed(m, back);
            }
            Outcome::Downloaded(_) | Outcome::Verified(_) => {
                record_stage(&local, Stage::Check, "", started, Err(update::UNREADABLE));
                self.check_failed(update::UNREADABLE.into(), back)
            }
        }
    }

    /// A check failed: said, and the update that was waiting still waits.
    fn check_failed(&mut self, why: String, back: Phase) {
        log("update: the check failed");
        self.upd.phase = back;
        self.upd.offer = None;
        self.upd.message = why;
        self.upd.error = true;
    }

    /// The file the brain names must be the one in our folder, with its
    /// signed manifest beside it.
    fn kept_here(&self, f: &Folder, offer: &Offer) -> bool {
        let expected = f.path().join(&offer.name);
        offer.path.as_deref().map(|p| p.to_string_lossy().to_lowercase())
            == Some(expected.to_string_lossy().to_lowercase())
            && f.exists(update::MANIFEST)
            && f.exists(update::SIGNATURE)
    }

    fn downloaded(&mut self, o: Outcome) {
        self.upd.phase = Phase::Idle;
        let waiting = std::mem::take(&mut self.upd.resume);
        let started = self.upd.result_started;
        let local = self.upd.local.clone();
        let target = self.upd.result_version.clone();
        let offer = match o {
            Outcome::Downloaded(offer) => offer,
            Outcome::Failed(m) => {
                record_stage(&local, Stage::Download, &target, started, Err(&m));
                return self.download_failed(m, waiting);
            }
            _ => {
                record_stage(&local, Stage::Download, &target, started, Err(update::UNREADABLE));
                return self.download_failed(update::UNREADABLE.into(), waiting);
            }
        };
        let f = match Folder::open(&self.upd.local, false) {
            Ok(Some(f)) => f,
            Ok(None) => {
                record_stage(&local, Stage::Download, &target, started, Err(update::UNREADABLE));
                return self.download_failed(update::UNREADABLE.into(), waiting);
            }
            Err(e) => {
                record_stage(&local, Stage::Download, &target, started, Err(&e));
                return self.download_failed(e, waiting);
            }
        };
        // And the release the one this check offered.
        let same = self
            .upd
            .offer
            .as_ref()
            .is_some_and(|w| w.sha256 == offer.sha256 && w.size == offer.size && w.version == offer.version);
        if !same || !self.kept_here(&f, &offer) {
            record_stage(&local, Stage::Download, &target, started, Err(update::UNREADABLE));
            f.clean(&[]);
            self.upd.staged = None;
            return self.update_failed(update::UNREADABLE.into());
        }
        let staged = Staged::of(&offer);
        let said = format!("Heffy {} is downloaded and verified.", staged.version);
        record_stage(&local, Stage::Download, &staged.version, started, Ok(&said));
        f.clean(&staged.files());
        f.remove(update::DECLINED_FILE);
        log(&format!("update: Heffy {} is downloaded and verified", staged.version));
        self.upd.offer = None;
        self.upd.staged = Some(staged);
        self.upd.declined = false;
        self.upd.phase = Phase::Ready;
        self.upd.message.clear();
        self.upd.error = false;
    }

    /// The kept download after a restart: offered only when the brain
    /// verified it again; anything else is removed without a word (the usual
    /// case is that it was installed).
    fn reverified(&mut self, o: Outcome) {
        self.upd.phase = Phase::Idle;
        let started = self.upd.result_started;
        let target = self.upd.result_version.clone();
        let local = self.upd.local.clone();
        let Ok(Some(f)) = Folder::open(&self.upd.local, false) else {
            record_stage(
                &local,
                Stage::Verify,
                &target,
                started,
                Err("The updates folder is not available."),
            );
            return;
        };
        match o {
            Outcome::Verified(offer) if self.kept_here(&f, &offer) => {
                let staged = Staged::of(&offer);
                let said = format!("Heffy {} is verified again.", staged.version);
                record_stage(&local, Stage::Verify, &staged.version, started, Ok(&said));
                f.clean(&staged.files());
                log(&format!(
                    "update: Heffy {} is downloaded, verified again, and waits to be installed",
                    staged.version
                ));
                self.upd.declined = update::declined(&f, &staged.version);
                self.upd.staged = Some(staged);
                self.upd.phase = Phase::Ready;
            }
            Outcome::Failed(m) => {
                record_stage(&local, Stage::Verify, &target, started, Err(&m));
                log("update: the kept download did not verify again and was removed");
                f.clean(&[]);
            }
            _ => {
                record_stage(&local, Stage::Verify, &target, started, Err(update::UNREADABLE));
                log("update: the kept download did not verify again and was removed");
                f.clean(&[]);
            }
        }
    }

    /// The download of a newer release failed. A waiting update may have
    /// been touched by it, so it is not trusted as it was: the brain checks
    /// it again, and it is offered again only if that passes.
    fn download_failed(&mut self, why: String, waiting: bool) {
        self.update_failed(why);
        if waiting && self.upd.staged.is_some() {
            log("update: the waiting update is checked again");
            self.upd.staged = None;
            self.upd.phase = Phase::Verifying;
            self.ports.updates.send(UpdateReq::Verify {
                current: CURRENT.into(),
                local: self.upd.local.clone(),
            });
        }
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
            UiAction::CheckUpdates { injected: true } => {
                log("update: a check asked by a program, so nothing was checked");
            }
            UiAction::CheckUpdates { .. } if self.busy() => {
                log("update: a check asked during a task, so nothing was checked");
            }
            UiAction::CheckUpdates { .. } => self.check_updates(true),
            UiAction::RestartToUpdate { injected } => self.restart_to_update(injected),
            UiAction::UpdateNoticeShown => {
                // Seeing the notice decides nothing: automatic checks start
                // only when the person turns them on, on the notice or in
                // Settings (R1-7). Until then the setting stays unset.
            }
            UiAction::UpdateNotice { injected: true, .. } => {
                log("update: the notice was answered by a program, so nothing changed");
            }
            UiAction::UpdateNotice { .. } if self.busy() => {
                log("update: the notice was answered during a task, so nothing changed");
            }
            UiAction::UpdateNotice { keep, .. } => {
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
    /// not decided yet, and never while it runs as administrator.
    fn update_notice_due(&self) -> bool {
        self.ports.updates.can_install()
            && !self.ports.updates.elevated()
            && self.settings.onboarded
            && self.settings.update_auto.is_none()
    }

    /// Restart: never while the agent acts. The waiter is started now (it
    /// checks the installer before anything runs), then Heffy quits.
    fn restart_to_update(&mut self, injected: bool) {
        if injected {
            log("update: a synthetic Restart was ignored");
            self.trace("restart_to_update:injected".into());
            return;
        }
        let Some(s) = self.upd.staged.clone().filter(|_| self.upd.phase == Phase::Ready) else {
            return;
        };
        if self.busy() {
            log("update: restart refused while a task runs");
            self.notice(update::STOP_TASK_FIRST);
            return;
        }
        // Asked for in person: a prompt declined earlier no longer holds it back.
        if let Ok(Some(f)) = Folder::open(&self.upd.local, false) {
            f.remove(update::DECLINED_FILE);
        }
        self.upd.declined = false;
        match self.ports.updates.launch(&self.upd.local, &s, true) {
            Ok(()) => {
                log(&format!("update: installing Heffy {} and opening it again", s.version));
                self.upd.phase = Phase::Installing;
                self.shutdown();
                self.quit = true;
                self.effects.push(Effect::Quit);
            }
            Err(e) => {
                log("update: the installer could not be started");
                record_stage(&self.upd.local, Stage::Install, &s.version, now_unix(), Err(&e));
                self.upd.staged = None;
                self.upd.phase = Phase::Idle;
                if let Ok(Some(f)) = Folder::open(&self.upd.local, false) {
                    f.clean(&[]);
                }
                self.upd.message = e;
                self.upd.error = true;
            }
        }
    }

    /// Quit with a downloaded update: it installs now (Windows asks first),
    /// unless the person said no to that prompt for this version before.
    pub(super) fn update_on_quit(&mut self) {
        if self.upd.phase != Phase::Ready || self.upd.declined {
            return;
        }
        let Some(s) = self.upd.staged.clone() else { return };
        match self.ports.updates.launch(&self.upd.local, &s, false) {
            Ok(()) => {
                log(&format!("update: installing Heffy {} after quitting", s.version));
                self.upd.phase = Phase::Installing;
            }
            Err(_) => log("update: the installer could not be started at quit"),
        }
    }

    /// Quit without a real click: nothing is installed, and the person can
    /// still press Restart on the card later.
    pub(super) fn update_quit_ignored(&self) {
        if self.upd.phase == Phase::Ready {
            log("update: Quit without a real click does not install the update");
        }
    }

    pub(super) fn update_view(&self) -> UpdateView {
        let u = &self.upd;
        let (phase, progress) = match u.phase {
            Phase::Idle => ("idle", None),
            Phase::Checking => ("checking", None),
            Phase::Downloading(p) => ("downloading", Some(p)),
            Phase::Verifying => ("verifying", None),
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
        let class: Option<ErrorClass> = if u.error {
            Some(retry::classify(&u.message))
        } else {
            None
        };
        let action = retry::action_for(class, self.ports.updates.can_install(), &u.message);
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
            notice: self.update_notice_due(),
            can_install: self.ports.updates.can_install(),
            admin: self.ports.updates.elevated(),
            declined: u.declined && u.phase == Phase::Ready,
            action: action.as_str().into(),
        }
    }
}
