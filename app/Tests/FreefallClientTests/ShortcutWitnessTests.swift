import Foundation
import Testing

@testable import FreefallClient
import FreefallCore

/// H1c, S14e: the talk and open shortcuts are judged by the key press the
/// input tap saw, not by whether Heffy was acting at the time. Nothing is
/// posted and no tap is installed: presses are fed to `record`.
@Suite struct ShortcutWitnessTests {
    let talk = Shortcut.defaultTalk  // ⌃Space
    let control: UInt64 = 0x0004_0000
    let capsLock: UInt64 = 0x0001_0000

    func witness() -> (ShortcutWitness, Box) {
        let w = ShortcutWitness()
        let b = Box()
        w.clock = { b.t }
        return (w, b)
    }

    final class Box: @unchecked Sendable { var t = 100.0 }

    @Test func thePersonsPressCountsAndIsUsedOnce() {
        let (w, _) = witness()
        w.record(keyCode: 49, flags: control | capsLock, sourcePID: 0, userData: 0, autorepeat: false)
        #expect(w.take(talk) == .person)  // caps lock does not matter
        #expect(w.take(talk) == .unseen)  // the same press never answers twice
    }

    @Test func aPostedPressNeverCounts() {
        let (w, _) = witness()
        w.record(keyCode: 49, flags: control, sourcePID: 0, userData: Freefall.eventTag, autorepeat: false)
        #expect(w.take(talk) == .posted("the key was posted by Heffy"))
        w.record(keyCode: 49, flags: control, sourcePID: 4242, userData: 0, autorepeat: false)
        #expect(w.take(talk) == .posted("the key was posted by another program (process 4242)"))
    }

    @Test func onlyTheExactShortcutWithinASecondMatches() {
        let (w, b) = witness()
        w.record(keyCode: 49, flags: 0, sourcePID: 0, userData: 0, autorepeat: false)  // a plain Space typed
        w.record(keyCode: 49, flags: control | 0x0002_0000, sourcePID: 0, userData: 0, autorepeat: false)  // ⌃⇧Space
        #expect(w.take(talk) == .unseen)
        w.record(keyCode: 49, flags: control, sourcePID: 0, userData: 0, autorepeat: false)
        b.t += ShortcutWitness.window + 0.1
        #expect(w.take(talk) == .unseen)  // too old to be the press the hotkey fired for
    }

    /// The agent typing the same key, or holding it, does not hide the
    /// person's press, and the person's earlier press does not cover a later posted one.
    @Test func theNewestPressDecidesAndOlderOnesAreUsedUp() {
        let (w, _) = witness()
        w.record(keyCode: 49, flags: control, sourcePID: 0, userData: 0, autorepeat: false)
        w.record(keyCode: 49, flags: control, sourcePID: 0, userData: 0, autorepeat: true)  // a repeat is no press
        w.record(keyCode: 49, flags: control, sourcePID: 777, userData: 0, autorepeat: false)
        #expect(w.take(talk) == .posted("the key was posted by another program (process 777)"))
        #expect(w.take(talk) == .unseen)  // the person's older press went with it
        w.record(keyCode: 49, flags: 0, sourcePID: 0, userData: Freefall.eventTag, autorepeat: false)  // the agent types a space
        w.record(keyCode: 49, flags: control, sourcePID: 0, userData: 0, autorepeat: false)
        #expect(w.take(talk) == .person)
    }

    @Test func aPressAlreadySeenIsDecidedAtOnce() {
        let (w, _) = witness()
        w.record(keyCode: 49, flags: control, sourcePID: 0, userData: 0, autorepeat: false)
        var got: ShortcutWitness.Verdict?
        w.decide(talk, wait: 0) { got = $0 }
        #expect(got == .person)  // at once, and no tap was installed for it
        #expect(!w.running)
    }
}
