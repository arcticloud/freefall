import Foundation
import Testing
@testable import FreefallCore

/// The wake word's rules on the Mac side, the same as the Windows app's
/// (clients/windows-app/src/contracts.rs check_wake_word, session.rs wake_rate_ok).
@Suite struct WakeWordTests {
    func problem(_ name: String) -> String? {
        if case .failure(let p) = WakeWord.check(name) { return p.message }
        return nil
    }

    @Test func namesTheBrainAccepts() {
        #expect((try? WakeWord.check("Heffy").get()) == "Heffy")
        #expect((try? WakeWord.check("  Hey   Heffy ").get()) == "Hey Heffy")
        #expect((try? WakeWord.check("Mister-Heffy").get()) == "Mister-Heffy")
        // Cyrillic, as a whole name.
        #expect((try? WakeWord.check("\u{0425}\u{0435}\u{0444}\u{0444}\u{0438}").get()) == "\u{0425}\u{0435}\u{0444}\u{0444}\u{0438}")
    }

    @Test func namesItRefuses() {
        #expect(problem("Al") == WakeWord.needsLetters)
        #expect(problem(String(repeating: "a", count: 21)) == WakeWord.needsLetters)
        #expect(problem("Heffy2") == WakeWord.oneAlphabet)
        #expect(problem("Heffy \u{0425}\u{0435}\u{0444}") == WakeWord.oneAlphabet)
        #expect(problem("Héffy") == WakeWord.oneAlphabet)
        #expect(problem("Hmm") == WakeWord.needsVowel)
        #expect(problem("hey") == WakeWord.tooCommon)
        #expect(problem("okay then") == WakeWord.tooCommon)
        #expect(problem("\u{043F}\u{0440}\u{0438}\u{0432}\u{0435}\u{0442}") == WakeWord.tooCommon)
        // An everyday word next to a rare one is fine.
        #expect(problem("hey Heffy") == nil)
    }

    @Test func sameNameIgnoresCaseAndSpaces() {
        #expect(WakeWord.same("Heffy", " heffy "))
        #expect(!WakeWord.same("Heffy", "Hefty"))
        #expect(!WakeWord.same(nil, "Heffy"))
    }

    @Test func aDetectionASecondAndTenAMinuteAtMost() {
        var r = WakeRate()
        // take(now:) is mutating, so each answer is read before #expect.
        func take(_ t: Double) -> Bool { r.take(now: t) }
        #expect(take(100))
        #expect(!take(100.5))
        #expect(take(101.2))
        for i in 2..<10 { #expect(take(100 + Double(i) * 2)) }
        #expect(!take(130))  // the eleventh within the minute
        #expect(take(161))  // the first ones left the minute
    }

    @Test func modelLines() {
        #expect(WakeModelState.parse("ready") == .ready)
        #expect(WakeModelState.parse("missing\n") == .missing)
        #expect(WakeModelState.parse("unavailable") == .unavailable)
        #expect(WakeModelState.parse("progress 0.42") == .downloading(0.42))
        #expect(WakeModelState.parse("progress 7") == .downloading(1))
        #expect(WakeModelState.parse("error The download failed.") == .failed("The download failed."))
        #expect(WakeModelState.parse("something else") == nil)
    }

    @Test func soundVerdict() {
        let samples: [WakeSoundVerdict.Sample] = stride(from: 10.0, through: 13.0, by: 0.1).map { (at: $0, playing: false) }
        #expect(WakeSoundVerdict.verdict(samples, from: 10, to: 13, muted: []) == .silent)
        // Not sampling, a hole, or a sample that could not be read: cannot tell.
        #expect(WakeSoundVerdict.verdict(nil, from: 10, to: 13, muted: []) == .unknown)
        #expect(WakeSoundVerdict.verdict(samples.filter { $0.at < 11 || $0.at > 12 }, from: 10, to: 13, muted: []) == .unknown)
        #expect(WakeSoundVerdict.verdict(samples, from: 9, to: 13, muted: []) == .unknown)
        var unread = samples
        unread[5].playing = nil
        #expect(WakeSoundVerdict.verdict(unread, from: 10, to: 13, muted: []) == .unknown)
        // Another program playing: playing, unless Heffy's own voice muted the stream then.
        var playing = samples
        playing[12].playing = true
        #expect(WakeSoundVerdict.verdict(playing, from: 10, to: 13, muted: []) == .playing)
        #expect(WakeSoundVerdict.verdict(playing, from: 10, to: 13, muted: [(start: 11, end: 11.5)]) == .silent)
        #expect(WakeSoundVerdict.verdict(playing, from: 10, to: 13, muted: [(start: 11, end: nil)]) == .silent)
    }

    @Test func wakeStartCarriesOneNameAndTheSensitivity() throws {
        let data = try JSONEncoder().encode(WakeStart(word: "Heffy", sensitivity: .low))
        let obj = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        #expect(obj?["words"] as? [String] == ["Heffy"])
        #expect(obj?["sensitivity"] as? String == "low")
    }
}
