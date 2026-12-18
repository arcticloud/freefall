//! Built-in updates in the controller, against a fake update worker.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use super::*;
use crate::update::{Offer, Outcome, Staged, UpdateMsg, UpdatePort, UpdateReq};

const SHA: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[derive(Default)]
pub(super) struct Rec {
    reqs: Vec<UpdateReq>,
    launches: Vec<(PathBuf, Staged, bool)>,
    cannot_install: bool,
    launch_fails: bool,
}

thread_local! {
    static REC: RefCell<Rec> = RefCell::new(Rec::default());
}

fn rec<T>(f: impl FnOnce(&mut Rec) -> T) -> T {
    REC.with(|r| f(&mut r.borrow_mut()))
}

/// The harness's update port: what the controller asked, and what it started.
pub(super) struct FakeUpdates;
impl UpdatePort for FakeUpdates {
    fn send(&mut self, req: UpdateReq) {
        rec(|r| r.reqs.push(req));
    }
    fn can_install(&self) -> bool {
        !rec(|r| r.cannot_install)
    }
    fn launch(&mut self, dir: &Path, s: &Staged, relaunch: bool) -> Result<(), String> {
        if rec(|r| r.launch_fails) {
            return Err(
                "The downloaded installer no longer matches the signed manifest, so it was not installed.".into(),
            );
        }
        rec(|r| r.launches.push((dir.to_path_buf(), s.clone(), relaunch)));
        Ok(())
    }
}

fn offer(version: &str) -> Offer {
    Offer {
        version: version.into(),
        name: "Heffy-windows-x64.msi".into(),
        sha256: SHA.into(),
        size: 4,
        notes_url: format!("https://github.com/arcticloud/heffy/releases/tag/v{version}"),
        releases_url: crate::update::RELEASES_URL.into(),
        path: None,
    }
}

fn update(h: &mut Harness, m: UpdateMsg) {
    h.internal.send(Internal::Update(m)).unwrap();
    h.ctl.tick();
}

fn updates_dir(h: &Harness) -> PathBuf {
    crate::update::updates_dir(&h.local)
}

/// A check the person asked for finds 0.9.0, downloads and verifies it.
fn to_ready(h: &mut Harness) -> Staged {
    h.act(UiAction::CheckUpdates);
    assert_eq!(
        rec(|r| r.reqs.last().cloned()),
        Some(UpdateReq::Check {
            current: env!("CARGO_PKG_VERSION").into()
        })
    );
    assert_eq!(h.ctl.view().update.phase, "checking");
    update(h, UpdateMsg::Checked(Outcome::Available(offer("0.9.0"))));
    let dir = updates_dir(h);
    assert_eq!(
        rec(|r| r.reqs.last().cloned()),
        Some(UpdateReq::Download {
            current: env!("CARGO_PKG_VERSION").into(),
            dir: dir.clone()
        })
    );
    assert_eq!(h.ctl.view().update.phase, "downloading");
    update(h, UpdateMsg::Progress(0.5));
    assert_eq!(h.ctl.view().update.progress, Some(0.5));
    std::fs::write(dir.join("Heffy-windows-x64.msi"), b"abcd").unwrap();
    update(
        h,
        UpdateMsg::Downloaded(Outcome::Downloaded(Offer {
            path: Some(dir.join("Heffy-windows-x64.msi")),
            ..offer("0.9.0")
        })),
    );
    let v = &h.ctl.view().update;
    assert_eq!((v.phase.as_str(), v.version.as_str(), v.size), ("ready", "0.9.0", 4));
    Staged::of(&offer("0.9.0"))
}

#[test]
fn a_check_downloads_a_verified_update_and_the_panel_offers_restart() {
    let mut h = Harness::connected(accepted());
    let s = to_ready(&mut h);
    assert!(
        updates_dir(&h).join(crate::update::READY_FILE).exists(),
        "kept for the next start"
    );
    // Never restarts or installs by itself: nothing was started.
    assert!(rec(|r| r.launches.is_empty()));
    assert!(!h.ctl.quitting());
    // Restart installs it and opens Heffy again.
    h.act(UiAction::RestartToUpdate);
    assert_eq!(rec(|r| r.launches.clone()), vec![(updates_dir(&h), s, true)]);
    assert!(h.ctl.quitting());
    assert!(h.ctl.take_effects().contains(&Effect::Quit));
}

#[test]
fn a_downloaded_update_installs_when_the_person_quits() {
    let mut h = Harness::connected(accepted());
    let s = to_ready(&mut h);
    h.act(UiAction::Quit);
    assert_eq!(
        rec(|r| r.launches.clone()),
        vec![(updates_dir(&h), s, false)],
        "installs, does not reopen"
    );
}

#[test]
fn quitting_without_an_update_starts_nothing() {
    let mut h = Harness::connected(accepted());
    h.act(UiAction::Quit);
    assert!(rec(|r| r.launches.is_empty()));
}

#[test]
fn restart_waits_until_the_task_ends() {
    let mut h = Harness::connected(accepted());
    to_ready(&mut h);
    h.event(super::task(1, "active", "read the page"));
    h.act(UiAction::RestartToUpdate);
    assert!(rec(|r| r.launches.is_empty()) && !h.ctl.quitting());
    assert!(h.ctl.view().notices.iter().any(|n| n == crate::update::STOP_TASK_FIRST));
    assert_eq!(h.ctl.view().update.phase, "ready");
}

#[test]
fn an_installer_that_fails_its_last_check_is_dropped_and_said() {
    let mut h = Harness::connected(accepted());
    to_ready(&mut h);
    rec(|r| r.launch_fails = true);
    h.act(UiAction::RestartToUpdate);
    assert!(!h.ctl.quitting(), "Heffy keeps running");
    let v = h.ctl.view().update.clone();
    assert_eq!(v.phase, "idle");
    assert!(v.error && v.message.contains("no longer matches"));
    assert!(!updates_dir(&h).join("Heffy-windows-x64.msi").exists());
}

#[test]
fn the_answers_a_person_sees() {
    let mut h = Harness::connected(accepted());
    h.act(UiAction::CheckUpdates);
    update(
        &mut h,
        UpdateMsg::Checked(Outcome::UpToDate("Heffy is up to date.".into())),
    );
    let v = h.ctl.view().update.clone();
    assert_eq!(
        (v.phase.as_str(), v.message.as_str(), v.error),
        ("idle", "Heffy is up to date.", false)
    );
    assert!(v.last_check > 0.0);
    h.act(UiAction::CheckUpdates);
    update(
        &mut h,
        UpdateMsg::Checked(Outcome::Failed(
            "The update is not signed by Heffy's update key, so it was refused.".into(),
        )),
    );
    let v = h.ctl.view().update.clone();
    assert!(v.error && v.message.contains("not signed"));
    assert_eq!(
        rec(|r| r
            .reqs
            .iter()
            .filter(|q| matches!(q, UpdateReq::Download { .. }))
            .count()),
        0
    );
}

#[test]
fn a_download_the_brain_puts_elsewhere_or_for_another_release_is_refused() {
    let mut h = Harness::connected(accepted());
    h.act(UiAction::CheckUpdates);
    update(&mut h, UpdateMsg::Checked(Outcome::Available(offer("0.9.0"))));
    let elsewhere = Offer {
        path: Some(PathBuf::from(r"C:\Users\Public\Heffy-windows-x64.msi")),
        ..offer("0.9.0")
    };
    update(&mut h, UpdateMsg::Downloaded(Outcome::Downloaded(elsewhere)));
    assert_eq!(h.ctl.view().update.phase, "idle");
    assert!(h.ctl.view().update.error);
    h.act(UiAction::CheckUpdates);
    update(&mut h, UpdateMsg::Checked(Outcome::Available(offer("0.9.0"))));
    let dir = updates_dir(&h);
    let other = Offer {
        path: Some(dir.join("Heffy-windows-x64.msi")),
        sha256: "c".repeat(64),
        ..offer("0.9.0")
    };
    update(&mut h, UpdateMsg::Downloaded(Outcome::Downloaded(other)));
    assert_eq!(h.ctl.view().update.phase, "idle");
    h.act(UiAction::RestartToUpdate);
    assert!(rec(|r| r.launches.is_empty()));
}

#[test]
fn a_copy_not_installed_by_the_installer_only_says_an_update_exists() {
    rec(|r| r.cannot_install = true);
    let mut h = Harness::connected(accepted());
    h.act(UiAction::CheckUpdates);
    update(&mut h, UpdateMsg::Checked(Outcome::Available(offer("0.9.0"))));
    let v = h.ctl.view().update.clone();
    assert_eq!(v.phase, "idle");
    assert!(v.message.contains("0.9.0") && v.message.contains("releases page"));
    assert!(
        !v.can_install && !v.notice,
        "no notice either: nothing updates by itself here"
    );
    assert!(rec(|r| !r.reqs.iter().any(|q| matches!(q, UpdateReq::Download { .. }))));
}

#[test]
fn the_first_check_notice_comes_before_any_automatic_check() {
    let mut h = Harness::connected(accepted());
    assert_eq!(h.ctl.settings().update_auto, None);
    assert!(h.ctl.view().update.notice, "the panel shows the notice");
    // Nothing is checked by itself while undecided.
    h.ctl.tick();
    assert!(rec(|r| r.reqs.is_empty()));
    // The panel showed it: automatic updates are on, saved, and the notice stays until its buttons.
    h.act(UiAction::UpdateNoticeShown);
    assert_eq!(h.ctl.settings().update_auto, Some(true));
    assert_eq!(crate::settings::load_present(&h.dir).0.update_auto, Some(true));
    assert!(h.ctl.view().update.notice);
    h.act(UiAction::UpdateNotice { keep: false });
    assert_eq!(h.ctl.settings().update_auto, Some(false));
    assert!(!h.ctl.view().update.notice);
    // Shown again later: a decision is never overridden.
    h.act(UiAction::UpdateNoticeShown);
    assert_eq!(h.ctl.settings().update_auto, Some(false));
}

#[test]
fn keep_on_closes_the_notice_and_keeps_updates_on() {
    let mut h = Harness::connected(accepted());
    h.act(UiAction::UpdateNoticeShown);
    h.act(UiAction::UpdateNotice { keep: true });
    assert_eq!(h.ctl.settings().update_auto, Some(true));
    assert!(!h.ctl.view().update.notice);
}

#[test]
fn no_notice_before_onboarding_is_done() {
    let mut h = harness_with(Settings {
        disclosure_accepted: true,
        ..Settings::default()
    });
    h.ctl.start();
    assert!(!h.ctl.view().update.notice);
    h.act(UiAction::UpdateNoticeShown);
    assert_eq!(h.ctl.settings().update_auto, None);
}

#[test]
fn a_ready_update_is_found_again_at_the_next_start() {
    let mut h = Harness::connected(accepted());
    let s = to_ready(&mut h);
    let (dir, rec_) = (h.dir.clone(), h.rec.clone());
    drop(h);
    let mut again = super::harness_at(dir, rec_);
    again.ctl.start();
    let v = again.ctl.view().update.clone();
    assert_eq!((v.phase.as_str(), v.version.as_str()), ("ready", s.version.as_str()));
}

#[test]
fn the_daily_check_runs_once_a_day_only_when_on() {
    let checks = || rec(|r| r.reqs.iter().filter(|q| matches!(q, UpdateReq::Check { .. })).count());
    // Undecided: never, however long Heffy runs.
    let mut h = Harness::connected(accepted());
    h.ctl.updates_started_ago(std::time::Duration::from_secs(3600));
    h.ctl.tick();
    assert_eq!(checks(), 0);
    // Off: never.
    let mut h = Harness::connected(Settings {
        update_auto: Some(false),
        ..accepted()
    });
    h.ctl.updates_started_ago(std::time::Duration::from_secs(3600));
    h.ctl.tick();
    assert_eq!(checks(), 0);
    // On: not in the first 30 seconds, then once.
    let mut h = Harness::connected(Settings {
        update_auto: Some(true),
        ..accepted()
    });
    h.ctl.tick();
    assert_eq!(checks(), 0, "not right at start");
    h.ctl.updates_started_ago(crate::update::FIRST_CHECK_AFTER);
    h.ctl.tick();
    assert_eq!(checks(), 1);
    update(
        &mut h,
        UpdateMsg::Checked(Outcome::Failed(
            "Could not reach GitHub. Check your connection and try again.".into(),
        )),
    );
    h.ctl.tick();
    h.ctl.tick();
    assert_eq!(checks(), 1, "a failed check waits for tomorrow too");
    assert!(
        crate::update::read_last_check(&updates_dir(&h)) > 0.0,
        "kept on disk for the next start"
    );
    // A daily find downloads by itself; installing still waits for the person.
    let mut h = Harness::connected(Settings {
        update_auto: Some(true),
        ..accepted()
    });
    let _ = std::fs::remove_file(updates_dir(&h).join(crate::update::LAST_CHECK_FILE));
    h.ctl.updates_started_ago(crate::update::FIRST_CHECK_AFTER);
    h.ctl.tick();
    update(&mut h, UpdateMsg::Checked(Outcome::Available(offer("0.9.0"))));
    assert_eq!(h.ctl.view().update.phase, "downloading");
    assert!(rec(|r| r.launches.is_empty()));
}
