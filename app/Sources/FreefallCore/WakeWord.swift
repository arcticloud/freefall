import Foundation

// The wake word (protocol/README.md "Wake word"): the brain listens on this
// Mac for the assistant's name, then for one request after it. Off by
// default; the app turns it on in Settings > Voice. The same rules as the
// Windows app (clients/windows-app/src/contracts.rs, clients/core/src/session.rs).

/// How eagerly the brain's detector takes a sound for the name.
public enum WakeSensitivity: String, CaseIterable, Codable, Sendable {
    case low, normal, high

    public var title: String {
        switch self {
        case .low: return "Low (fewer false starts)"
        case .normal: return "Normal"
        case .high: return "High (hears it from further away)"
        }
    }
}

/// `wake.sound`: was this computer playing sound while the name and the
/// request were heard (S17). Silent starts the request hands-free; playing
/// or unknown makes the brain ask "Heard: ..." first.
public enum WakeSound: String, Codable, Sendable {
    case silent, playing, unknown
}

public enum WakeWord {
    /// The name Heffy listens for unless the person picks another.
    public static let defaultName = "Heffy"
    /// The brain records a request after the name for at most this long
    /// (wake_listen.py MAX_REQUEST_S).
    public static let requestSeconds = 15
    /// How long the brain has to answer wake.start before the app gives up (S20).
    public static let answerWait: Double = 20
    /// A request after the name with no wake.ended this long after the name
    /// ends as heard nothing on the app's side.
    public static let heardMax: Double = 30
    /// After Heffy's own voice stops, the name is not listened for this long more.
    public static let sayTail: Double = 0.6

    public static let needsLetters = "The name needs 3 to 20 letters."
    public static let oneAlphabet = "Use only Latin or only Cyrillic letters, with a space or hyphen between words."
    public static let needsVowel = "The name needs a vowel, or Heffy cannot hear it."
    public static let tooCommon = "That word comes up in everyday speech, so Heffy would wake all the time. Pick a name people rarely say."
    public static let unsupported = "The connected brain does not listen for a name (it is older than this app, or was started by hand). The microphone stays closed."
    public static let noAnswer = "The brain did not start listening for the name in time."
    public static let brainStopped = "The brain stopped listening for the name."

    /// Everyday words that would wake Heffy all the time (contracts.rs WAKE_COMMON).
    static let common: Set<String> = [
        "hey", "hello", "hiya", "yes", "yeah", "yep", "yup", "nope", "okay", "alright", "sure", "fine", "good",
        "great", "cool", "right", "well", "stop", "wait", "cancel", "please", "thanks", "sorry", "what", "why",
        "who", "how", "where", "when", "the", "and", "you", "your", "this", "that", "then", "there", "here",
        "now", "just", "like", "really", "maybe", "not", "but", "for", "all", "one", "two",
        "\u{043D}\u{0435}\u{0442}", "\u{0432}\u{043E}\u{0442}", "\u{0442}\u{0430}\u{043A}", "\u{044D}\u{0442}\u{043E}",
        "\u{043A}\u{0430}\u{043A}", "\u{0447}\u{0442}\u{043E}", "\u{0433}\u{0434}\u{0435}", "\u{043A}\u{0442}\u{043E}",
        "\u{0442}\u{0430}\u{043C}", "\u{0442}\u{0443}\u{0442}", "\u{0443}\u{0436}\u{0435}", "\u{0435}\u{0449}\u{0435}",
        "\u{0435}\u{0449}\u{0451}", "\u{043F}\u{0440}\u{0438}\u{0432}\u{0435}\u{0442}", "\u{043F}\u{043E}\u{043A}\u{0430}",
        "\u{043E}\u{043A}\u{0435}\u{0439}", "\u{0430}\u{0433}\u{0430}", "\u{0443}\u{0433}\u{0443}", "\u{0441}\u{0442}\u{043E}\u{043F}",
        "\u{0430}\u{043B}\u{043B}\u{043E}", "\u{0441}\u{043B}\u{0443}\u{0448}\u{0430}\u{0439}",
        "\u{0441}\u{043F}\u{0430}\u{0441}\u{0438}\u{0431}\u{043E}",
        "\u{043F}\u{043E}\u{0436}\u{0430}\u{043B}\u{0443}\u{0439}\u{0441}\u{0442}\u{0430}", "\u{0434}\u{0430}\u{0432}\u{0430}\u{0439}",
        "\u{043B}\u{0430}\u{0434}\u{043D}\u{043E}", "\u{0445}\u{043E}\u{0440}\u{043E}\u{0448}\u{043E}",
        "\u{043F}\u{043E}\u{043D}\u{044F}\u{0442}\u{043D}\u{043E}", "\u{043A}\u{043E}\u{0440}\u{043E}\u{0447}\u{0435}",
        "\u{0431}\u{043B}\u{0438}\u{043D}", "\u{043C}\u{043D}\u{0435}", "\u{043C}\u{0435}\u{043D}\u{044F}",
        "\u{0442}\u{0435}\u{0431}\u{044F}", "\u{0435}\u{0433}\u{043E}", "\u{043E}\u{043D}\u{0430}", "\u{043E}\u{043D}\u{0438}",
        "\u{043D}\u{0430}\u{0434}\u{043E}", "\u{043C}\u{043E}\u{0436}\u{043D}\u{043E}", "\u{043D}\u{0443}\u{0436}\u{043D}\u{043E}",
        "\u{0441}\u{0435}\u{0439}\u{0447}\u{0430}\u{0441}", "\u{043F}\u{043E}\u{0442}\u{043E}\u{043C}",
        "\u{0442}\u{043E}\u{0436}\u{0435}", "\u{043F}\u{0440}\u{043E}\u{0441}\u{0442}\u{043E}", "\u{043E}\u{0447}\u{0435}\u{043D}\u{044C}",
        "\u{0437}\u{0434}\u{0435}\u{0441}\u{044C}", "\u{0438}\u{0437}\u{0432}\u{0438}\u{043D}\u{0438}",
    ]

    static let vowels: Set<Character> = Set(
        "AEIOUYaeiouy\u{0410}\u{0415}\u{0401}\u{0418}\u{041E}\u{0423}\u{042B}\u{042D}\u{042E}\u{042F}\u{0430}\u{0435}\u{0451}\u{0438}\u{043E}\u{0443}\u{044B}\u{044D}\u{044E}\u{044F}"
    )

    static func isLatin(_ c: Character) -> Bool {
        guard let s = c.unicodeScalars.first, c.unicodeScalars.count == 1 else { return false }
        return (0x41...0x5A).contains(s.value) || (0x61...0x7A).contains(s.value)
    }

    static func isCyrillic(_ c: Character) -> Bool {
        guard let s = c.unicodeScalars.first, c.unicodeScalars.count == 1 else { return false }
        return (0x410...0x44F).contains(s.value) || s.value == 0x401 || s.value == 0x451
    }

    /// The name as the brain accepts it (3 to 20 Latin or Cyrillic letters,
    /// words split by one space or hyphen, not only everyday words), tidied;
    /// `.failure` says why not, in words for Settings.
    public static func check(_ name: String) -> Result<String, WakeNameProblem> {
        let w = name.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
        let letters = w.filter { $0.isLetter }.count
        guard (3...20).contains(letters) else { return .failure(WakeNameProblem(needsLetters)) }
        let parts = w.split(separator: " ", omittingEmptySubsequences: false)
            .flatMap { $0.split(separator: "-", omittingEmptySubsequences: false) }
        func all(_ test: (Character) -> Bool) -> Bool { parts.allSatisfy { !$0.isEmpty && $0.allSatisfy(test) } }
        guard all(isLatin) || all(isCyrillic) else { return .failure(WakeNameProblem(oneAlphabet)) }
        guard w.contains(where: { vowels.contains($0) }) else { return .failure(WakeNameProblem(needsVowel)) }
        guard !parts.allSatisfy({ common.contains($0.lowercased()) }) else { return .failure(WakeNameProblem(tooCommon)) }
        return .success(w)
    }

    /// The same name as the brain compares it.
    public static func same(_ a: String?, _ b: String?) -> Bool {
        guard let a, let b else { return false }
        return a.trimmingCharacters(in: .whitespaces).lowercased() == b.trimmingCharacters(in: .whitespaces).lowercased()
    }
}

/// Why a name cannot be listened for.
public struct WakeNameProblem: Error, Equatable, Sendable {
    public var message: String
    public init(_ message: String) { self.message = message }
}

/// S19: at most one detection a second and ten a minute count; the rest are dropped.
public struct WakeRate: Sendable {
    public static let minGap: Double = 1
    public static let maxPerMinute = 10
    var hits: [Double] = []
    public init() {}

    /// Takes a detection at `now` (seconds, monotonic) when it is within the rate.
    public mutating func take(now: Double) -> Bool {
        hits.removeAll { now - $0 >= 60 }
        if hits.count >= Self.maxPerMinute { return false }
        if let last = hits.last, now - last < Self.minGap { return false }
        hits.append(now)
        return true
    }
}

/// The detector's model on this Mac, as `freefall wake-model status|install`
/// reports it.
public enum WakeModelState: Equatable, Sendable {
    case checking
    /// No sherpa-onnx in this brain: nothing to download into.
    case unavailable
    case missing
    case downloading(Double)
    case ready
    case failed(String)

    /// One line of `wake-model` output, or nil when it is not one.
    public static func parse(_ line: String) -> WakeModelState? {
        let t = line.trimmingCharacters(in: .whitespacesAndNewlines)
        switch t {
        case "ready": return .ready
        case "missing": return .missing
        case "unavailable": return .unavailable
        default: break
        }
        if t.hasPrefix("progress "), let p = Double(t.dropFirst("progress ".count)), p.isFinite {
            return .downloading(min(1, max(0, p)))
        }
        if t.hasPrefix("error ") { return .failed(String(t.dropFirst("error ".count))) }
        return nil
    }
}

/// Was this computer playing sound while the name and the request after it
/// were heard (S17)? The app samples whether any other program sends audio
/// to an output device, about ten times a second, while the wake stream is
/// open. Samples taken while Heffy's own voice muted the stream do not count
/// as sound (the detector heard nothing then). A hole in the samples, or a
/// sample that could not be read, is "cannot tell", never "silent".
public enum WakeSoundVerdict {
    /// The name was said before `wake.detected` arrived: look back this far.
    public static let lookback: Double = 2.5
    /// Samples further apart than this leave a hole.
    public static let maxGap: Double = 0.3

    /// One sample: when (monotonic seconds) and whether another program was
    /// playing (nil: it could not be read).
    public typealias Sample = (at: Double, playing: Bool?)
    /// Spans the stream was muted for Heffy's own voice (end nil: still muted).
    public typealias Muted = [(start: Double, end: Double?)]

    public static func verdict(_ samples: [Sample]?, from: Double, to: Double, muted: Muted) -> WakeSound {
        guard let samples else { return .unknown }
        func heard(_ t: Double) -> Bool { !muted.contains { t >= $0.start && ($0.end.map { t <= $0 } ?? true) } }
        let inside = samples.filter { $0.at >= from && $0.at <= to }
        if inside.contains(where: { heard($0.at) && $0.playing == true }) { return .playing }
        if inside.contains(where: { $0.playing == nil }) { return .unknown }
        guard let first = inside.first, let last = inside.last else { return .unknown }
        var covered = first.at - from <= maxGap && to - last.at <= maxGap
        if covered {
            for (a, b) in zip(inside, inside.dropFirst()) where b.at - a.at > maxGap {
                covered = false
                break
            }
        }
        return covered ? .silent : .unknown
    }
}
