import AppKit
import CoreGraphics
import Foundation
import FreefallCore

/// Input Freefall posts itself, so nothing it posts can answer its own
/// question (the confirmation pill): events carry `Freefall.eventTag`, and
/// the executor marks the time it spends acting, plus a short grace for
/// events still in flight once it returns.
public final class InjectedInput: @unchecked Sendable {
    public static let shared = InjectedInput()
    /// Seconds after the executor returns during which input still counts as its own.
    public static let grace = 0.3

    var clock: () -> Double = { ProcessInfo.processInfo.systemUptime }
    private let lock = NSLock()
    private var active = 0
    private var lastEnd = -Double.infinity

    public init() {}

    public func begin() {
        lock.lock()
        active += 1
        lock.unlock()
    }

    public func end() {
        lock.lock()
        active = max(0, active - 1)
        lastEnd = clock()
        lock.unlock()
    }

    /// The executor is acting, or stopped less than `grace` seconds ago.
    public var posting: Bool {
        lock.lock()
        defer { lock.unlock() }
        return active > 0 || clock() - lastEnd < Self.grace
    }

    /// An event Freefall posted (kCGEventSourceUserData is its tag).
    public static func isOurs(_ event: CGEvent?) -> Bool {
        event?.getIntegerValueField(.eventSourceUserData) == Freefall.eventTag
    }
}

/// Whether the press a button is handling now is the person's (S14a, S14e).
/// An AppKit or SwiftUI button runs its action for a click, for a key on the
/// focused button, and for an AXPress that any program with the
/// Accessibility permission can send. During an AX request
/// `NSApp.currentEvent` is nil or the last real event, which passes a check
/// of its source. So a press counts as the person's only when the event
/// being handled is a mouse-up or a key, fresh, in the button's own window,
/// from the hardware: no source process, and not tagged by Heffy.
public enum RealPress {
    public enum Verdict: Equatable, Sendable {
        /// A fresh click (or key, `key: true`) from the hardware in the right window.
        case person(key: Bool)
        /// A program posted the event (Heffy or another one): never counts.
        case posted(String)
        /// No real press is being handled: an accessibility action, an old
        /// event, another window. Counts only on the VoiceOver path.
        case notAPress(String)
    }

    /// The event being handled is older than this: it is not what pressed the button (seconds).
    public static let maxAge = 0.5
    static let clicks: Set<NSEvent.EventType> = [.leftMouseUp, .rightMouseUp]
    static let keys: Set<NSEvent.EventType> = [.keyDown, .keyUp]

    /// Pure, for tests. `sourcePID` nil: the event has no CGEvent to read.
    public static func verdict(type: NSEvent.EventType?, inWindow: Bool, age: Double,
                               sourcePID: Int64?, tagged: Bool) -> Verdict {
        guard let type else { return .notAPress("no click or key is being handled (an accessibility action)") }
        guard clicks.contains(type) || keys.contains(type) else {
            return .notAPress("the event being handled is not a click or a key (an accessibility action)")
        }
        if tagged { return .posted("the event was posted by Heffy") }
        guard let pid = sourcePID else { return .notAPress("the event has no source to check") }
        if pid != 0 { return .posted("the event was posted by another program (process \(pid))") }
        guard inWindow else { return .notAPress("the click or key went to another window (an accessibility action)") }
        guard age >= 0, age <= maxAge else {
            return .notAPress("the last click or key is \(String(format: "%.1f", age)) s old (an accessibility action)")
        }
        return .person(key: keys.contains(type))
    }

    /// The event AppKit is handling now (main thread), checked against the button's window.
    public static func current(in isButtonWindow: (NSWindow) -> Bool) -> Verdict {
        let e = (NSApp as NSApplication?)?.currentEvent
        let cg = e?.cgEvent
        let inWindow = e?.window.map { isButtonWindow($0) } ?? false
        return verdict(type: e?.type, inWindow: inWindow,
                       age: ProcessInfo.processInfo.systemUptime - (e?.timestamp ?? 0),
                       sourcePID: cg?.getIntegerValueField(.eventSourceUnixProcessID), tagged: InjectedInput.isOurs(cg))
    }
}
