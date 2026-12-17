import CoreGraphics
import Foundation
import FreefallCore

/// Listen-only CGEventTap: tells the session when the user touches the mouse
/// or keyboard (stop, NACK) and when Esc is pressed twice (stop everything).
/// It never modifies or blocks events. Events Freefall posts carry
/// `Freefall.eventTag` and are ignored.
public final class UserInputTap {
    public var onDecision: ((InputArbiter.Decision, ObservedInput) -> Void)?
    /// Every Esc the user presses (not ours): stops speech and clears ink.
    public var onEscape: (() -> Void)?
    /// Whether the session is planning or running a command the user can interrupt.
    public var agentBusy: () -> Bool = { false }
    public private(set) var arbiter = InputArbiter()
    public private(set) var error: String?
    let clock: SessionClock
    var tap: CFMachPort?
    var source: CFRunLoopSource?

    public init(clock: SessionClock) { self.clock = clock }

    public static let mask: CGEventMask = {
        let types: [CGEventType] = [.keyDown, .keyUp, .flagsChanged, .leftMouseDown, .rightMouseDown, .otherMouseDown,
                                    .leftMouseUp, .mouseMoved, .leftMouseDragged, .rightMouseDragged, .scrollWheel]
        return types.reduce(CGEventMask(0)) { $0 | (CGEventMask(1) << $1.rawValue) }
    }()

    /// Reduce a CGEvent to what the arbiter needs. Pure; tests feed synthetic events.
    public static func observe(_ type: CGEventType, _ event: CGEvent, time: Double) -> ObservedInput? {
        let kind: ObservedInput.Kind
        switch type {
        case .keyDown: kind = .keyDown
        case .keyUp: kind = .keyUp
        case .flagsChanged: kind = .flagsChanged
        case .leftMouseDown, .rightMouseDown, .otherMouseDown: kind = .mouseDown
        case .leftMouseUp, .rightMouseUp, .otherMouseUp: kind = .mouseUp
        case .mouseMoved: kind = .mouseMove
        case .leftMouseDragged, .rightMouseDragged, .otherMouseDragged: kind = .mouseDrag
        case .scrollWheel: kind = .scroll
        default: return nil
        }
        let isKey = kind == .keyDown || kind == .keyUp || kind == .flagsChanged
        let code = (kind == .keyDown || kind == .keyUp) ? UInt16(event.getIntegerValueField(.keyboardEventKeycode)) : nil
        let p = isKey ? nil : Optional(event.location)
        let flags = kind == .flagsChanged ? Optional(event.flags.rawValue & modifierMask) : nil
        return ObservedInput(kind: kind, keyCode: code, userData: event.getIntegerValueField(.eventSourceUserData), time: time,
                             x: p.map { Double($0.x) }, y: p.map { Double($0.y) }, flags: flags)
    }

    /// The device-independent modifier bits: caps lock, shift, control,
    /// option, command and fn. Side (left/right) and coalescing bits are left
    /// out, so a remapper's virtual keyboard reporting the same modifiers
    /// counts as the same state (#371).
    public static let modifierMask: UInt64 = (CGEventFlags.maskAlphaShift.rawValue | CGEventFlags.maskShift.rawValue
        | CGEventFlags.maskControl.rawValue | CGEventFlags.maskAlternate.rawValue | CGEventFlags.maskCommand.rawValue
        | CGEventFlags.maskSecondaryFn.rawValue)

    /// How much pointer motion counts as the user taking over.
    public var tolerance: PointerTolerance = .standard {
        didSet { arbiter.apply(tolerance) }
    }

    /// Feed one event through the arbiter (also used by tests).
    @discardableResult
    public func handle(_ input: ObservedInput) -> InputArbiter.Decision {
        if input.kind == .keyDown, input.keyCode == 53, !input.isOurs { onEscape?() }
        let d = arbiter.observe(input, agentBusy: agentBusy())
        if d != .ignore { onDecision?(d, input) }
        return d
    }

    public func resetKillSwitch() { arbiter.killSwitch.reset() }

    /// Install on the main run loop. Needs Accessibility or Input Monitoring;
    /// returns false (and sets `error`) when the system refuses.
    @discardableResult
    public func start() -> Bool {
        let ref = Unmanaged.passUnretained(self).toOpaque()
        let cb: CGEventTapCallBack = { _, type, event, refcon in
            guard let refcon else { return Unmanaged.passUnretained(event) }
            let me = Unmanaged<UserInputTap>.fromOpaque(refcon).takeUnretainedValue()
            if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                if let t = me.tap { CGEvent.tapEnable(tap: t, enable: true) }
            } else if let o = UserInputTap.observe(type, event, time: me.clock.now()) {
                me.handle(o)
            }
            return Unmanaged.passUnretained(event)
        }
        guard let t = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .listenOnly,
                                        eventsOfInterest: Self.mask, callback: cb, userInfo: ref)
        else {
            error = "cannot create the input tap (grant Accessibility or Input Monitoring)"
            return false
        }
        tap = t
        source = CFMachPortCreateRunLoopSource(nil, t, 0)
        CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
        CGEvent.tapEnable(tap: t, enable: true)
        return true
    }

    public func stop() {
        if let t = tap { CGEvent.tapEnable(tap: t, enable: false) }
        if let s = source { CFRunLoopRemoveSource(CFRunLoopGetMain(), s, .commonModes) }
        tap = nil
        source = nil
    }
}

/// Who pressed a global shortcut (talk, open the command box): the person,
/// or a program (H1c, S14e, as on Windows). A Carbon hotkey fires for keys
/// any program posts and says nothing about where the key came from, so a
/// listen-only tap records each key press with its source (Heffy's tag, the
/// posting process) and the hotkey handler asks about the press itself. A
/// time window around Heffy's own actions would drop the person's real press
/// while the agent waits or types, and let another program's press through.
/// Main thread only: the tap and the hotkeys both run on the main run loop.
public final class ShortcutWitness: @unchecked Sendable {
    public static let shared = ShortcutWitness()

    public enum Verdict: Equatable, Sendable {
        case person
        case posted(String)
        /// The tap saw no such press (it is not running, or the press has not reached it).
        case unseen
    }

    struct Press {
        let keyCode: UInt16
        let modifiers: Set<Shortcut.Modifier>
        let time: Double
        let posted: String?
        var used = false
    }

    /// A press older than this is not the one a hotkey fires for now (seconds).
    public static let window = 1.0
    /// How long a hotkey waits for its press to reach the tap (seconds).
    public static let wait = 0.15
    var clock: () -> Double = { ProcessInfo.processInfo.systemUptime }
    private(set) var presses: [Press] = []
    private var tap: CFMachPort?
    private var source: CFRunLoopSource?
    public var running: Bool { tap != nil }

    public init() {}

    /// One key press as the tap saw it. Auto-repeats are not presses.
    public func record(keyCode: UInt16, flags: UInt64, sourcePID: Int64, userData: Int64, autorepeat: Bool) {
        guard !autorepeat else { return }
        let posted: String? = userData == Freefall.eventTag ? "the key was posted by Heffy"
            : sourcePID != 0 ? "the key was posted by another program (process \(sourcePID))" : nil
        let now = clock()
        presses.removeAll { now - $0.time > Self.window }
        presses.append(Press(keyCode: keyCode, modifiers: Shortcut.modifiers(fromFlags: flags), time: now, posted: posted))
        if presses.count > 32 { presses.removeFirst(presses.count - 32) }
    }

    /// The newest press of `shortcut` not yet answered, within `window`: it
    /// and every press before it are used up, so a later hotkey cannot reuse
    /// the person's press for a key a program posted after it.
    public func take(_ shortcut: Shortcut) -> Verdict {
        let now = clock()
        guard let i = presses.lastIndex(where: {
            !$0.used && now - $0.time <= Self.window && $0.keyCode == shortcut.keyCode && $0.modifiers == shortcut.modifiers
        }) else { return .unseen }
        for j in 0...i { presses[j].used = true }
        if let why = presses[i].posted { return .posted(why) }
        return .person
    }

    /// Calls `done` with the verdict for the press a hotkey just fired for:
    /// at once when the tap has it, else once it arrives or after `wait`.
    public func decide(_ shortcut: Shortcut, wait: Double = ShortcutWitness.wait, done: @escaping (Verdict) -> Void) {
        let first = take(shortcut)
        if first != .unseen {
            done(first)
            return
        }
        if !running { start() }
        guard running, wait > 0 else {
            done(.unseen)
            return
        }
        let deadline = clock() + wait
        func check() {
            let v = take(shortcut)
            if v != .unseen || !running || clock() >= deadline {
                done(v)
                return
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.02) { check() }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.02) { check() }
    }

    /// Install on the main run loop (needs Accessibility or Input
    /// Monitoring). False when the system refuses; asked again at the next press.
    @discardableResult
    public func start() -> Bool {
        if running { return true }
        let ref = Unmanaged.passUnretained(self).toOpaque()
        let cb: CGEventTapCallBack = { _, type, event, refcon in
            guard let refcon else { return Unmanaged.passUnretained(event) }
            let me = Unmanaged<ShortcutWitness>.fromOpaque(refcon).takeUnretainedValue()
            if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                if let t = me.tap { CGEvent.tapEnable(tap: t, enable: true) }
            } else if type == .keyDown {
                me.record(keyCode: UInt16(event.getIntegerValueField(.keyboardEventKeycode)), flags: event.flags.rawValue,
                          sourcePID: event.getIntegerValueField(.eventSourceUnixProcessID),
                          userData: event.getIntegerValueField(.eventSourceUserData),
                          autorepeat: event.getIntegerValueField(.keyboardEventAutorepeat) != 0)
            }
            return Unmanaged.passUnretained(event)
        }
        let mask = CGEventMask(1) << CGEventType.keyDown.rawValue
        guard let t = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .listenOnly,
                                        eventsOfInterest: mask, callback: cb, userInfo: ref)
        else { return false }
        tap = t
        source = CFMachPortCreateRunLoopSource(nil, t, 0)
        CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
        CGEvent.tapEnable(tap: t, enable: true)
        return true
    }
}
