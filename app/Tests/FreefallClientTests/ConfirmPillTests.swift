import AppKit
import CoreGraphics
import Foundation
import Testing

@testable import FreefallClient
import FreefallCore

/// The confirmation pill never says yes on its own: Now has no Return shortcut,
/// ignores the first second, ignores input Heffy or another program posted (tagged, or while
/// the executor acts), and every approval is logged with its source. No
/// event is posted: CGEvents are built only to read their fields.
@Suite struct ConfirmPillTests {
    final class Box: @unchecked Sendable {
        var t = 100.0
        var injected: String?
        var answers: [(String, Bool)] = []
        var log: [String] = []
    }

    func model() -> (BuddyModel, Box) {
        let m = BuddyModel()
        let b = Box()
        m.clock = { b.t }
        m.injectedReason = { b.injected }
        m.assistiveApproval = { true }
        m.onConfirm = { id, ok in b.answers.append((id, ok)) }
        m.onLog = { b.log.append($0) }
        m.requestConfirm(id: "c1", summary: "Press Send", countdown: 10)
        return (m, b)
    }

    @Test func nowIgnoresTheFirstSecond() {
        let (m, b) = model()
        b.t = 100.9
        m.answerConfirm(true, source: .click)
        #expect(m.confirm != nil && b.answers.isEmpty)  // still waiting for the user
        #expect(b.log == ["confirmation c1: approval by click ignored: it came less than 1.0 s after the pill appeared"])
        b.t = 101.1
        m.answerConfirm(true, source: .click)
        #expect(m.confirm == nil && b.answers.count == 1 && b.answers[0] == ("c1", true))
    }

    @Test func inputFreefallPostedNeverApproves() {
        for reason in ["the event was posted by Heffy", "Heffy was posting input"] {
            let (m, b) = model()
            b.t = 105
            b.injected = reason
            for source in [BuddyModel.ConfirmSource.click, .key, .accessibility, .program] {
                m.answerConfirm(true, source: source)
            }
            #expect(m.confirm != nil && b.answers.isEmpty)
            #expect(b.log.count == 4 && b.log.allSatisfy { $0.hasSuffix("ignored: \(reason)") })
            // A "no" always counts, whatever sent it.
            m.answerConfirm(false, source: .key)
            #expect(m.confirm == nil && b.answers.count == 1 && b.answers[0] == ("c1", false))
        }
    }

    @Test func anAccessibilityActionApprovesOnlyWithVoiceOver() {
        let (m, b) = model()
        b.t = 102
        m.assistiveApproval = { false }
        m.answerConfirm(true, source: .accessibility)
        #expect(m.confirm != nil && b.answers.isEmpty)
        #expect(b.log == ["confirmation c1: approval by accessibility action ignored: accessibility actions approve only while VoiceOver is on"])
        m.answerConfirm(true, source: .click)  // a real click still counts
        #expect(b.answers.count == 1 && b.answers[0] == ("c1", true))
    }

    @Test func hoveringPausesTheCountdownThirtySecondsAtMost() {
        let (m, _) = model()
        var c = m.confirm!
        c.hoverStart = c.start
        #expect(abs(c.remaining(at: c.start + 20) - 10) < 0.01)
        #expect(c.remaining(at: c.start + 45) == 0)
    }

    @Test func inputAnotherProgramPostedIsNamed() throws {
        let e = try #require(CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: .zero, mouseButton: .left))
        e.setIntegerValueField(.eventSourceUnixProcessID, value: 4242)
        #expect(BuddyModel.postedByAnotherProgram(e) == "the event was posted by another program (process 4242)")
        e.setIntegerValueField(.eventSourceUnixProcessID, value: 0)
        #expect(BuddyModel.postedByAnotherProgram(e) == nil)
    }

    @Test func everyApprovalIsLoggedWithItsSource() {
        for (source, words) in [(BuddyModel.ConfirmSource.click, "click"), (.key, "key"),
                                (.accessibility, "accessibility action")] {
            let (m, b) = model()
            b.t = 101
            m.answerConfirm(true, source: source)
            #expect(b.log == ["confirmation c1 approved (\(words))"])
            #expect(b.answers.count == 1 && b.answers[0].1)
        }
        // A cancel is not an approval: nothing to log.
        let (m, b) = model()
        m.answerConfirm(false)
        #expect(b.log.isEmpty)
    }

    /// Return still on its way from the agent's typed line must not press Now:
    /// the pill has Esc for Cancel and no default action. (Read from the
    /// source: SwiftUI does not expose a view's shortcuts.)
    @Test func nowHasNoReturnShortcut() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources/FreefallClient/UI/BuddyViews.swift")
        let source = try String(contentsOf: file, encoding: .utf8)
        let start = try #require(source.range(of: "public struct ConfirmPill: View {"))
        let end = try #require(source.range(of: "struct PillTextButton", range: start.upperBound..<source.endIndex))
        let pill = String(source[start.lowerBound..<end.lowerBound])
        #expect(!pill.contains(".defaultAction"))
        #expect(pill.contains(".keyboardShortcut(.cancelAction)"))
    }

    // MARK: Only a real press approves

    /// An AXPress runs the button's action with no event, or with the last
    /// real one still current: only a fresh hardware click or key in the
    /// button's own window counts as the person's.
    @Test func onlyAFreshHardwarePressInTheWindowIsThePersons() {
        func v(_ type: NSEvent.EventType?, inWindow: Bool = true, age: Double = 0.05,
               pid: Int64? = 0, tagged: Bool = false) -> RealPress.Verdict {
            RealPress.verdict(type: type, inWindow: inWindow, age: age, sourcePID: pid, tagged: tagged)
        }
        #expect(v(.leftMouseUp) == .person(key: false))
        #expect(v(.keyDown) == .person(key: true))
        #expect(v(.keyUp) == .person(key: true))
        // An AXPress: no event, or not a click or key.
        #expect(v(nil) == .notAPress("no click or key is being handled (an accessibility action)"))
        #expect(v(.mouseMoved) == .notAPress("the event being handled is not a click or a key (an accessibility action)"))
        #expect(v(.leftMouseDown) == .notAPress("the event being handled is not a click or a key (an accessibility action)"))
        // The last real click, still current during an AXPress: too old, or another window.
        #expect(v(.leftMouseUp, age: 1.2) == .notAPress("the last click or key is 1.2 s old (an accessibility action)"))
        #expect(v(.leftMouseUp, age: -1) != .person(key: false))
        #expect(v(.leftMouseUp, inWindow: false) == .notAPress("the click or key went to another window (an accessibility action)"))
        // Posted by a program.
        #expect(v(.leftMouseUp, pid: 4242) == .posted("the event was posted by another program (process 4242)"))
        #expect(v(.keyDown, tagged: true) == .posted("the event was posted by Heffy"))
        #expect(v(.leftMouseUp, pid: nil) == .notAPress("the event has no source to check"))
    }

    @Test func anythingButAPersonsPressIsAnAccessibilityAction() {
        #expect(ConfirmPill.source(of: .person(key: false)) == .click)
        #expect(ConfirmPill.source(of: .person(key: true)) == .key)
        #expect(ConfirmPill.source(of: .posted("x")) == .accessibility)
        #expect(ConfirmPill.source(of: .notAPress("x")) == .accessibility)
        // And an accessibility action approves only while VoiceOver runs.
        let (m, b) = model()
        b.t = 103
        m.assistiveApproval = { false }
        m.answerConfirm(true, source: ConfirmPill.source(of: .notAPress("no click or key is being handled")))
        #expect(m.confirm != nil && b.answers.isEmpty)
    }

    /// The Now button itself is out of the accessibility tree, so no program
    /// can find it and send AXPress; the pill's named action stays for
    /// VoiceOver. (Read from the source: SwiftUI does not expose modifiers.)
    @Test func nowIsHiddenFromAccessibility() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources/FreefallClient/UI/BuddyViews.swift")
        let source = try String(contentsOf: file, encoding: .utf8)
        let start = try #require(source.range(of: "Button(wake ? \"Start it\" : \"Now\")"))
        let end = try #require(source.range(of: ".padding(.leading, 6)", range: start.upperBound..<source.endIndex))
        let now = String(source[start.lowerBound..<end.lowerBound])
        #expect(now.contains(".accessibilityHidden(true)"))
        #expect(source.contains(".accessibilityAction(named: wake ? \"Start it\" : \"Do it now\") { onApprove(.accessibility) }"))
    }

    // MARK: Freefall's own input

    @Test func theExecutorMarksTheTimeItActs() {
        let tracker = InjectedInput()
        var t = 50.0
        tracker.clock = { t }
        #expect(!tracker.posting)
        tracker.begin()
        #expect(tracker.posting)
        tracker.begin()
        tracker.end()
        #expect(tracker.posting)  // the outer one still runs
        tracker.end()
        t += InjectedInput.grace / 2
        #expect(tracker.posting)  // events still in flight
        t += InjectedInput.grace
        #expect(!tracker.posting)
    }

    @Test func anExecutedLineCountsAsPosting() {
        let tracker = InjectedInput()
        var t = 50.0
        tracker.clock = { t }
        let e = Executor(mode: .drive, poster: RecordingPoster())
        e.injected = tracker
        _ = e.execute(.press(keys: ["return"]), mapping: nil)
        #expect(tracker.posting)
        t += 1
        #expect(!tracker.posting)
    }

    @Test func ourTagIsRecognised() throws {
        let tagged = try #require(CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: true))
        tagged.setIntegerValueField(.eventSourceUserData, value: Freefall.eventTag)
        let plain = try #require(CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: true))
        #expect(InjectedInput.isOurs(tagged))
        #expect(!InjectedInput.isOurs(plain))
        #expect(!InjectedInput.isOurs(nil))
    }

    @Test func theOverlayDropsKeysAndClicksFreefallPosted() throws {
        let key = try #require(CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: true))
        let click = try #require(CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown,
                                         mouseCursorPosition: CGPoint(x: 10, y: 10), mouseButton: .left))
        for (type, event) in [(NSEvent.EventType.keyDown, key), (.leftMouseDown, click)] {
            #expect(!OverlayPanel.dropsInjected(type, event), "a user's \(type) goes through")
            event.setIntegerValueField(.eventSourceUserData, value: Freefall.eventTag)
            #expect(OverlayPanel.dropsInjected(type, event), "Freefall's own \(type) is dropped")
        }
        for type in [NSEvent.EventType.keyUp, .leftMouseUp, .rightMouseDown, .otherMouseUp, .flagsChanged] {
            #expect(OverlayPanel.dropsInjected(type, key))
        }
    }
}
