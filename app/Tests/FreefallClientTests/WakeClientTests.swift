import Foundation
import Testing
@testable import FreefallClient
@testable import FreefallCore

/// The client half of the wake word (protocol/README.md "Wake word"): what
/// the brain says about the name counts only while this client listens for
/// it (S19, S20), a request heard after it starts only on a real person's
/// yes or a silent report (S17), and never on a policy.
@MainActor
@Suite struct WakeClientTests {
    final class Box<T> { var value: T; init(_ v: T) { value = v } }

    func session(wake: Bool = true, overlay: Bool = true, autoConfirm: Bool? = nil) -> (ClientSession, Box<[Envelope]>) {
        var cfg = SessionConfig()
        cfg.mode = .dryRun
        cfg.captureEnabled = false
        cfg.inputTap = false
        cfg.wake = wake
        cfg.autoConfirm = autoConfirm
        let s = ClientSession(config: cfg, overlay: overlay ? OverlayController() : nil)
        let sent = Box<[Envelope]>([])
        s.connection.sentTap = { sent.value.append($0) }
        return (s, sent)
    }

    func ev(_ type: String, _ data: [String: JSONValue]) -> Envelope { Envelope(type: type, ts: 0, data: .object(data)) }

    func created(wake: Bool) -> Envelope { ev(EventType.sessionCreated, ["session": "s1", "wake": .bool(wake)]) }

    /// "id:true" for each confirm.reply sent.
    func replies(_ sent: Box<[Envelope]>) -> [String] {
        sent.value.filter { $0.type == EventType.confirmReply }.compactMap {
            guard case .object(let o) = $0.data, case .string(let id) = o["confirm_id"], case .bool(let ok) = o["approved"] else { return nil }
            return "\(id):\(ok)"
        }
    }

    /// A session listening for "Heffy", acknowledged by the brain.
    func listening() -> (ClientSession, Box<[Envelope]>, Box<[String]>) {
        let (s, sent) = session()
        let heard = Box<[String]>([])
        s.events.wakeDetected = { heard.value.append("detected \($0.word)") }
        s.events.wakeEnded = { heard.value.append("ended \($0.heard)") }
        s.handle(created(wake: true))
        #expect(s.startWake(name: "Heffy", sensitivity: .normal))
        s.handle(ev(EventType.wakeState, ["on": true, "word": "Heffy", "heard_as": ["HEH-fee"]]))
        #expect(s.wakeListen)
        return (s, sent, heard)
    }

    @Test func onlyTheAppOffersTheWakeWord() {
        #expect(session().0.capabilities.contains("wake"))
        #expect(!session(wake: false).0.capabilities.contains("wake"))
        #expect(!session(overlay: false).0.capabilities.contains("wake"))
    }

    @Test func noWakeStartToABrainThatDoesNotListenForNames() {
        let (s, sent) = session()
        #expect(!s.startWake(name: "Heffy", sensitivity: .normal))  // before session.created
        s.handle(created(wake: false))
        #expect(!s.startWake(name: "Heffy", sensitivity: .normal))
        #expect(!sent.value.contains { $0.type == EventType.wakeStart })
    }

    @Test func wakeStartCarriesTheName() throws {
        let (s, sent) = session()
        s.handle(created(wake: true))
        #expect(s.startWake(name: "Heffy", sensitivity: .high))
        let start = try #require(sent.value.last)
        #expect(start.type == EventType.wakeStart)
        #expect(start.data == .object(["words": ["Heffy"], "sensitivity": "high"]))
        s.stopWake()
        #expect(sent.value.last?.type == EventType.wakeStop)
        #expect(!s.wakeListen)
    }

    @Test func anAnswerForAnotherNameIsIgnored() {
        let (s, _) = session()
        s.handle(created(wake: true))
        s.startWake(name: "Heffy", sensitivity: .normal)
        s.handle(ev(EventType.wakeState, ["on": true, "word": "Jarvis"]))
        #expect(!s.wakeListen)
        s.sendWakeAudio(Data([1, 2]), seq: 1)
        #expect(s.connection.sentFrames == 0)  // no wake audio before the brain answered for this name
    }

    @Test func detectionsCountOnlyForTheNameWhileListening() {
        let (s, _, heard) = listening()
        s.wakeClock = { 100 }
        s.handle(ev(EventType.wakeDetected, ["word": "Jarvis", "at": 1]))
        s.handle(ev(EventType.wakeDetected, ["word": "heffy", "at": 1]))
        s.handle(ev(EventType.wakeDetected, ["word": "Heffy", "at": 1]))  // one request at a time
        #expect(heard.value == ["detected heffy"])
        s.handle(ev(EventType.wakeEnded, ["heard": false]))
        s.handle(ev(EventType.wakeEnded, ["heard": false]))  // no detection taken for this one
        #expect(heard.value == ["detected heffy", "ended false"])
        // The next detection within a second is over the rate.
        s.wakeClock = { 100.4 }
        s.handle(ev(EventType.wakeDetected, ["word": "Heffy", "at": 2]))
        #expect(heard.value.count == 2)
        // After the brain stops listening nothing counts.
        s.wakeClock = { 105 }
        s.handle(ev(EventType.wakeState, ["on": false]))
        s.handle(ev(EventType.wakeDetected, ["word": "Heffy", "at": 3]))
        #expect(heard.value.count == 2)
    }

    @Test func oneSoundReportPerHeardRequest() {
        let (s, sent, _) = listening()
        s.handle(ev(EventType.wakeDetected, ["word": "Heffy", "at": 1]))
        s.handle(ev(EventType.wakeEnded, ["heard": true]))
        #expect(s.sendWakeSound(.silent) == .silent)
        #expect(s.sendWakeSound(.silent) == nil)
        #expect(sent.value.filter { $0.type == EventType.wakeSound }.count == 1)
    }

    @Test func silenceIsNotReportedWhileFramesAreHeld() {
        let (s, sent, _) = listening()
        s.wakeClock = { 50 }
        s.handle(ev(EventType.wakeDetected, ["word": "Heffy", "at": 1]))
        s.handle(ev(EventType.wakeEnded, ["heard": true]))
        s.framesHeld = (.noBounds, 1)
        #expect(s.sendWakeSound(.silent) == .unknown)
        #expect(sent.value.last?.data == .object(["sound": "unknown"]))
    }

    @Test func aYesWithNoFrameSinceTheRequestIsANo() {
        let (s, sent, _) = listening()
        s.handle(ev(EventType.wakeDetected, ["word": "Heffy", "at": 1]))
        s.handle(ev(EventType.wakeEnded, ["heard": true]))
        s.handle(ev(EventType.confirmRequest, ["confirm_id": "w1", "summary": "Heard: open my mail", "countdown_s": 30, "wake": true]))
        #expect(s.overlay?.model.confirm?.wake == true)
        s.answerConfirm("w1", true)
        #expect(replies(sent).last == "w1:false")
        // Once a frame went out, the person's yes counts.
        s.handle(ev(EventType.confirmRequest, ["confirm_id": "w2", "summary": "Heard: open my mail", "countdown_s": 30, "wake": true]))
        s.wakeUnframed = nil
        s.answerConfirm("w2", true)
        #expect(replies(sent).last == "w2:true")
    }

    @Test func aHeardRequestPillWaitsLongEnoughToRead() {
        let (s, _, _) = listening()
        s.confirmCountdown = 3
        s.handle(ev(EventType.confirmRequest, ["confirm_id": "w1", "summary": "Heard: open my mail", "countdown_s": 30, "wake": true]))
        #expect(s.overlay?.model.confirm?.total == ClientSession.wakeConfirmFloor)
    }

    @Test func noPolicyAnswersAHeardRequest() {
        let (s, sent) = session(overlay: false, autoConfirm: true)
        s.handle(created(wake: true))
        s.handle(ev(EventType.confirmRequest, ["confirm_id": "w1", "summary": "Heard: delete everything", "countdown_s": 30, "wake": true]))
        s.handle(ev(EventType.confirmRequest, ["confirm_id": "c1", "summary": "Press Send", "countdown_s": 10]))
        #expect(replies(sent) == ["w1:false", "c1:true"])
    }
}
