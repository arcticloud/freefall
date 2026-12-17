import Foundation
import FreefallClient
import FreefallCore
import Testing
@testable import FreefallApp

/// H1d, M2, S18 as on Windows: while the agent acts or Live is on, the mode
/// never goes up (the popover's segments, the menu, anything that sets it)
/// and the wake word is never turned on (the menu bar item included).
@MainActor
@Suite struct SettingsLockTests {
    func lockedState() -> AppState {
        let s = onboardingState()
        s.quietSessions = true  // no detector, no microphone
        s.status = .connected
        s.label = .working
        #expect(s.settingsLocked)
        return s
    }

    @Test func onlyAModeThatActsLessCanBePickedWhileLocked() {
        let allowed = AppState.lockedModeChangeAllowed
        for from in InputMode.allCases {
            #expect(allowed(from, .dryRun) && allowed(from, .guide))
        }
        #expect(allowed(.drive, .background))
        #expect(!allowed(.background, .drive) && !allowed(.dryRun, .drive) && !allowed(.guide, .drive))
        #expect(!allowed(.dryRun, .background) && !allowed(.guide, .background))
    }

    @Test func theModeDoesNotGoUpWhileTheAgentActs() {
        let s = lockedState()
        s.mode = .guide
        s.mode = .drive
        #expect(s.mode == .guide)
        s.mode = .background
        #expect(s.mode == .guide)
        s.label = .idle  // the task is over
        #expect(!s.settingsLocked)
        s.mode = .drive
        #expect(s.mode == .drive)
        s.live = true  // Live locks too; going down still works
        s.mode = .background
        #expect(s.mode == .background)
        s.mode = .drive
        #expect(s.mode == .background)
    }

    @Test func theWakeWordIsNotTurnedOnWhileTheAgentActs() {
        let s = lockedState()
        s.wakeOn = false
        s.wakeOn = true
        #expect(!s.wakeOn)
        s.label = .idle
        s.wakeOn = true
        #expect(s.wakeOn)
        s.label = .working
        s.wakeOn = false  // off always counts
        #expect(!s.wakeOn)
    }

    /// The popover passes the lock to its mode segments. (Read from the
    /// source: SwiftUI does not expose a view's arguments.)
    @Test func thePopoverModeSegmentsFollowTheLock() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources/FreefallApp/PopoverView.swift")
        let source = try String(contentsOf: file, encoding: .utf8)
        #expect(source.contains("ModeSegments(mode: $state.mode, driveAllowed: state.driveConsent, locked: state.settingsLocked)"))
    }
}

/// Heffy's brain moved off Freefall's port 8765: the old default saved by an
/// earlier build moves with it, any other saved URL stays.
@Test func theOldDefaultBrainURLMovesToHeffysPort() {
    #expect(AppState.storedBrainURL(nil) == Freefall.defaultBrainURL)
    #expect(AppState.storedBrainURL("ws://127.0.0.1:8765/v1/session") == Freefall.defaultBrainURL)
    #expect(AppState.storedBrainURL("ws://127.0.0.1:9000/v1/session") == "ws://127.0.0.1:9000/v1/session")
    #expect(Freefall.defaultBrainURL.contains(":\(Brand.brainPort)/"))
}
