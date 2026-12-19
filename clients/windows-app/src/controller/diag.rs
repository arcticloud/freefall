//! "Export diagnostics" (Settings > About, issue #6): the controller's
//! part. One click starts the port's dialog and export; the port's report
//! is what the page shows (`AppView.diag`). No question, no network, no
//! key: the bundle is written where the person chose, on this computer.

use super::{Controller, applog::log};
use crate::contracts::DiagView;
use crate::diag_export;

impl Controller {
    /// The Settings > About action: one click, one zip, no question.
    pub(super) fn on_diag_action(&mut self) {
        // One at a time: a second click while the dialog or the export
        // runs is dropped (the page keeps the button busy anyway).
        if matches!(self.view.diag.phase.as_str(), "choosing" | "exporting") {
            log("diag: one export is already running");
            return;
        }
        self.view.diag = DiagView { phase: "exporting".into(), ..DiagView::default() };
        let facts = diag_export::app_facts(
            &self.view.version,
            crate::update::installed_here(),
            Some(&self.view.update),
        );
        self.ports.diag.export(facts);
        log("diag: export asked");
    }

    /// The port's report: where the zip was saved (or why not).
    pub(super) fn on_diag_done(&mut self, d: diag_export::DiagDone) {
        match (&d.path, &d.error) {
            (Some(p), _) => {
                log(&format!("diag: saved {}", p.display()));
                self.view.diag = DiagView {
                    phase: "saved".into(),
                    path: p.to_string_lossy().into_owned(),
                    error: String::new(),
                };
            }
            (None, Some(e)) => {
                log(&format!("diag: {e}"));
                self.view.diag = DiagView {
                    phase: "error".into(),
                    path: String::new(),
                    error: e.clone(),
                };
            }
            // The person closed the Save-as dialog: nothing happened.
            (None, None) => self.view.diag = DiagView { phase: "idle".into(), ..DiagView::default() },
        }
    }
}
