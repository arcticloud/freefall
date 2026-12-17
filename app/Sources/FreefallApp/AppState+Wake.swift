import AppKit
import FreefallClient
import FreefallCore

/// The wake word as the app drives it (one state per app run).
struct WakeRuntime {
    /// (name, sensitivity) wake.start was sent with; a change sends it again.
    var sent: WakeKey?
    /// wake.start was sent and its answer is awaited since then (S20).
    var asked: Double?
    /// The microphone is open for the wake stream.
    var mic = false
    /// When the name was heard: the sound report looks back from here (S17).
    var heardAt: Double?
    /// Heffy's own voice was playing at the last pass.
    var wasSpeaking = false
    /// The stream stays muted until then after Heffy's voice ends.
    var muteUntil: Double?
    /// The stream is muted now (Heffy's own voice): chunks are dropped.
    var muted = false
    /// Spans it was muted, for the sound report.
    var mutedSpans: WakeSoundVerdict.Muted = []
    /// The key the brain refused or never answered: not asked again until a setting changes.
    var refused: WakeKey?
    /// The model was fetched by itself once this run (wake turned on without it).
    var autoInstalled = false
    /// The screen is locked or another user is active (S21).
    var screenAway = false
    var timer: Timer?
    var observers: [NSObjectProtocol] = []
    var modelProcess: Process?
}

struct WakeKey: Equatable {
    var name: String
    var sensitivity: WakeSensitivity
}

extension AppState {
    static let wakeCannotListen = "Heffy cannot listen for its name"

    /// The name as wake.start sends it; nil while the name is not valid.
    var wakeKey: WakeKey? {
        guard case .success(let name) = WakeWord.check(wakeName) else { return nil }
        return WakeKey(name: name, sensitivity: wakeSensitivity)
    }

    /// Why the name typed in Settings cannot be used, or nil.
    var wakeNameProblem: String? {
        if case .failure(let p) = WakeWord.check(wakeName) { return p.message }
        return nil
    }

    /// Listen for the name now? On, agreed to, connected to a brain that
    /// listens for names, the model here, and the microphone not taken by
    /// the talk keys or Live.
    var wakeWanted: Bool {
        wakeOn && !quietSessions && disclosureAccepted && status == .connected && session != nil
            && session?.brainWake == true && !listening && !live && !wake.screenAway && wakeModel == .ready
            && wakeKey.map { $0 != wake.refused } == true
    }

    /// A setting changed: forget an old refusal and apply it on the next pass.
    func wakeSettingsChanged(turnedOn: Bool) {
        // S18: turning the wake word on is a safety setting. While the agent
        // acts or Live is on it waits, from the menu bar or anywhere else.
        if turnedOn, settingsLocked {
            NSLog("Heffy: turning the wake word on refused: settings are locked")
            wakeOn = false
            return
        }
        // Screenshots and tests: no detector, no microphone, no timer.
        guard !quietSessions else { return }
        wake.refused = nil
        wakeError = nil
        if turnedOn {
            if case .missing = wakeModel, !wake.autoInstalled {
                wake.autoInstalled = true
                installWakeModel()
            } else if wakeModel == .checking {
                refreshWakeModel()
            }
        }
        startWakeTimer()
        syncWake()
    }

    /// Passes over the wake state while it is on (and once more after it is turned off).
    func startWakeTimer() {
        watchScreenLock()
        guard wakeOn, wake.timer == nil else { return }
        let t = Timer(timeInterval: 0.25, repeats: true) { [weak self] _ in
            guard let self else { return }
            self.syncWake()
            if !self.wakeOn { self.wake.timer?.invalidate(); self.wake.timer = nil }
        }
        RunLoop.main.add(t, forMode: .common)
        wake.timer = t
    }

    /// S21: no listening while the screen is locked or another user is active.
    func watchScreenLock() {
        guard wake.observers.isEmpty else { return }
        let dnc = DistributedNotificationCenter.default()
        let ws = NSWorkspace.shared.notificationCenter
        func away(_ on: Bool) -> (Notification) -> Void {
            { [weak self] _ in
                DispatchQueue.main.async {
                    self?.wake.screenAway = on
                    self?.syncWake()
                }
            }
        }
        wake.observers = [
            dnc.addObserver(forName: Notification.Name("com.apple.screenIsLocked"), object: nil, queue: nil, using: away(true)),
            dnc.addObserver(forName: Notification.Name("com.apple.screenIsUnlocked"), object: nil, queue: nil, using: away(false)),
            ws.addObserver(forName: NSWorkspace.sessionDidResignActiveNotification, object: nil, queue: nil, using: away(true)),
            ws.addObserver(forName: NSWorkspace.sessionDidBecomeActiveNotification, object: nil, queue: nil, using: away(false)),
        ]
    }

    var wakeNow: Double { ProcessInfo.processInfo.systemUptime }

    /// Heffy's own voice is playing or queued (spoken replies, Live voice, the test reply).
    var ownVoiceSpeaking: Bool {
        session?.speaker?.speaking == true || testVoice?.speaking == true
    }

    /// Opens, re-aims or closes the wake stream to match the settings and
    /// the state, and mutes it while Heffy speaks so it does not wake itself.
    func syncWake() {
        if wakePaused != (wakeOn && wake.screenAway) { wakePaused = wakeOn && wake.screenAway }
        if wakeOn, status == .connected, let s = session, !s.brainWake, wakeError == nil, !quietSessions {
            wakeError = WakeWord.unsupported
        }
        guard wakeWanted, let key = wakeKey else {
            wakeOff(notify: true)
            return
        }
        let t = wakeNow
        if wake.mic {
            if wakeHeard, let at = wake.heardAt, t - at > WakeWord.heardMax {
                // The brain never ended this request: it ends here as heard nothing.
                NSLog("Heffy: wake: no wake.ended for the request after the name, dropped")
                wakeHeard = false
                wake.heardAt = nil
                overlay.model.setMicLevel(0)
                if !(listening || live) { overlay.model.set(state: .idle) }
            }
            if wake.sent != key && !wakeHeard {
                // The replacement detector needs its own acknowledgement and timeout.
                wakeOff(notify: true)
                sendWakeStart(key)
                return
            }
            let speaking = ownVoiceSpeaking
            if speaking {
                wake.wasSpeaking = true
            } else if wake.wasSpeaking {
                wake.wasSpeaking = false
                wake.muteUntil = max(wake.muteUntil ?? 0, t + WakeWord.sayTail)
            }
            setWakeMute(speaking || (wake.muteUntil.map { t < $0 } ?? false))
            return
        }
        if let asked = wake.asked {
            if wake.sent != key {
                sendWakeStart(key)  // changed while the brain was still answering
            } else if t - asked >= WakeWord.answerWait {
                NSLog("Heffy: wake: the brain did not answer wake.start in time")
                wake.refused = key
                wakeOff(notify: true)
                wakeError = WakeWord.noAnswer
                overlay.model.showError(Self.wakeCannotListen)
            }
            return
        }
        // wake.start goes ahead of the first chunk; the microphone opens
        // only when the brain answers for this name (S20).
        sendWakeStart(key)
    }

    func sendWakeStart(_ key: WakeKey) {
        guard session?.startWake(name: key.name, sensitivity: key.sensitivity) == true else { return }
        wake.sent = key
        wake.asked = wakeNow
    }

    /// The brain listens for the name it was asked for: open the microphone.
    func openWakeMic() -> Bool {
        mic.deviceID = chosenMicrophone
        audioWatchLock.lock()
        audioGeneration &+= 1
        let gen = audioGeneration
        audioWatchLock.unlock()
        mic.onLevel = { [weak self] lv in
            DispatchQueue.main.async {
                guard let self, self.audioGeneration == gen, self.wakeHeard else { return }
                self.overlay.model.setMicLevel(lv)
            }
        }
        mic.onChunk = { [weak self] c in
            DispatchQueue.main.async {
                guard let self, self.audioGeneration == gen, self.wake.mic, !self.wake.muted else { return }
                self.audioSeq &+= 1
                self.session?.sendWakeAudio(c, seq: self.audioSeq)
            }
        }
        if ownVoiceSpeaking {
            wake.wasSpeaking = true
            setWakeMute(true)
        }
        do {
            try mic.start()
        } catch {
            audioWatchLock.lock()
            audioGeneration &+= 1
            audioWatchLock.unlock()
            setWakeMute(false)
            wake.wasSpeaking = false
            session?.stopWake()
            wake.refused = wake.sent
            wake.sent = nil
            wakeError = "The microphone is not available: \(error.localizedDescription)"
            overlay.model.showError("Microphone unavailable")
            return false
        }
        wake.mic = true
        wakeSound.start()
        NSLog("Heffy: wake: listening for the name")
        return true
    }

    func setWakeMute(_ mute: Bool) {
        guard wake.muted != mute else { return }
        wake.muted = mute
        let t = wakeNow
        if mute {
            wake.mutedSpans.append((start: t, end: nil))
        } else if let last = wake.mutedSpans.last, last.end == nil {
            wake.mutedSpans[wake.mutedSpans.count - 1].end = t
        }
        wake.mutedSpans.removeAll { span in span.end.map { end in t - end > 60 } ?? false }
    }

    /// Closes the wake stream (talk keys, Live, off, disconnected).
    /// `notify`: tell the brain (wake.stop), which drops a request being said.
    func wakeOff(notify: Bool) {
        if !wake.mic {
            // Asked, never opened: the brain is told to stop all the same.
            if wake.asked != nil {
                wake.asked = nil
                wake.sent = nil
                if notify { session?.stopWake() }
            }
            if wakeListening { wakeListening = false }
            return
        }
        wake.asked = nil
        mic.stop()
        audioWatchLock.lock()
        audioGeneration &+= 1  // a late chunk from this stream goes nowhere
        audioWatchLock.unlock()
        wakeSound.stop()
        wake.mic = false
        wake.sent = nil
        wake.muteUntil = nil
        wake.wasSpeaking = false
        wake.muted = false
        wake.heardAt = nil
        wake.mutedSpans.removeAll()
        if notify { session?.stopWake() }
        if wakeHeard, !(listening || live) { overlay.model.set(state: .idle) }
        wakeHeard = false
        wakeListening = false
        overlay.model.setMicLevel(0)
        NSLog("Heffy: wake: stopped listening for the name")
    }

    /// S19: a detection is the app's own only while its wake stream is open
    /// for the name it sent, not muted for Heffy's voice, and not already
    /// hearing a request.
    func wakeDetectionIsOurs(_ word: String) -> Bool {
        guard let sent = wake.sent else { return false }
        return wakeWanted && wake.mic && !wakeHeard && wakeKey == sent && !wake.muted && WakeWord.same(sent.name, word)
    }

    /// The session's wake events.
    func wireWake(_ s: ClientSession) {
        s.events.wakeState = { [weak self, weak s] w in
            guard let self, let s, self.session === s else { return }
            self.wakeStateChanged(w)
        }
        s.events.wakeDetected = { [weak self, weak s] d in
            guard let self, let s, self.session === s else { return }
            guard self.wakeDetectionIsOurs(d.word) else {
                NSLog("Heffy: wake: a detection the app did not listen for, dropped")
                return
            }
            // Silence Heffy and listen. A stop stays a stop: only a request
            // that passed S17's rule clears it (a silent report, a real yes).
            self.wakeHeard = true
            self.wake.heardAt = self.wakeNow
            self.wake.muteUntil = nil
            s.stopSpeaking()
            if self.wakeChime { NSSound(named: "Tink")?.play() }
            self.overlay.model.set(state: .listening, text: "Listening")
        }
        s.events.wakeEnded = { [weak self, weak s] e in
            guard let self, let s, self.session === s, self.wakeHeard else { return }
            self.wakeHeard = false
            let accepted = e.heard && self.wakeWanted && self.wake.mic && self.wake.sent == self.wakeKey
                && !self.wake.muted && (self.wake.heardAt.map { self.wakeNow - $0 <= WakeWord.heardMax } ?? false)
            if accepted {
                self.reportWakeSound(s)
            } else {
                self.wake.heardAt = nil
            }
            self.overlay.model.setMicLevel(0)
            self.overlay.model.set(state: accepted ? .thinking : .idle)
        }
    }

    /// The name and a request were heard: tell the brain whether this Mac
    /// was playing sound meanwhile (S17).
    func reportWakeSound(_ s: ClientSession) {
        let t = wakeNow
        let heard = wake.heardAt ?? t
        wake.heardAt = nil
        let from = heard - WakeSoundVerdict.lookback
        let verdict = WakeSoundVerdict.verdict(wakeSound.samples(since: from), from: from, to: t, muted: wake.mutedSpans)
        let sent = s.sendWakeSound(verdict)
        NSLog("Heffy: wake: request heard; sound %@", sent?.rawValue ?? "not reported")
    }

    func wakeStateChanged(_ w: WakeStateEvent) {
        if w.on && w.error == nil {
            // S20: only an answer for the name the app asked for counts.
            guard let sent = wake.sent, WakeWord.same(sent.name, w.word) else {
                NSLog("Heffy: wake: an answer for a name not asked for, ignored")
                return
            }
            guard wakeWanted, wakeKey == sent, !wake.screenAway else { return }
            if let asked = wake.asked {
                guard wakeNow - asked < WakeWord.answerWait else { return }
                wake.asked = nil
                if !wake.mic, !openWakeMic() { return }
            }
            guard wake.mic else { return }  // answers a stream already closed
            wakeListening = true
            wakeHeardAs = w.heard_as ?? []
            wakeError = nil
            return
        }
        wakeListening = false
        if let why = w.error {
            NSLog("Heffy: wake: refused: %@", String(why.prefix(120)))
            if why.contains("not downloaded") { wakeModel = .missing }
            wake.refused = wake.sent ?? wakeKey
            wakeOff(notify: true)
            wakeError = why
            overlay.model.showError(Self.wakeCannotListen)
        } else if wake.mic {
            // The brain stopped listening unasked: close the microphone.
            NSLog("Heffy: wake: the brain stopped listening for the name")
            wake.refused = wake.sent
            wakeOff(notify: true)
            wakeError = WakeWord.brainStopped
        }
    }

    // MARK: - The detector's model (freefall wake-model)

    /// Reads whether the model is on this Mac (not while it downloads).
    func refreshWakeModel() {
        if case .downloading = wakeModel, wake.modelProcess != nil { return }
        runWakeModel(["status"])
    }

    /// At launch: with the wake word on, check the model and start the passes.
    func wakeLaunch() {
        guard wakeOn, !quietSessions else { return }
        refreshWakeModel()
        startWakeTimer()
    }

    /// Downloads the model (about 60 MB, from Hugging Face), only when the person asked for the wake word.
    func installWakeModel() {
        if case .downloading = wakeModel { return }
        wakeModel = .downloading(0)
        wakeError = nil
        runWakeModel(["install"])
    }

    func removeWakeModel() {
        wakeOff(notify: true)
        if wakeOn { wakeOn = false }
        runWakeModel(["remove"])
    }

    func cancelWakeModel() {
        wake.modelProcess?.terminate()
        wake.modelProcess = nil
        refreshWakeModel()
    }

    /// Runs `freefall wake-model ...` off the main thread; its lines update `wakeModel`.
    func runWakeModel(_ action: [String]) {
        guard !quietSessions else { return }
        wake.modelProcess?.terminate()
        guard let cmd = try? BrainProcess.tool(["wake-model"] + action) else {
            wakeModel = .unavailable
            return
        }
        let p = Process(), out = Pipe()
        p.executableURL = URL(fileURLWithPath: cmd.executable)
        p.arguments = cmd.arguments
        p.standardOutput = out
        p.standardError = FileHandle.nullDevice
        p.standardInput = FileHandle.nullDevice
        wake.modelProcess = p
        let onMain: (@escaping () -> Void) -> Void = { f in
            DispatchQueue.main.async { [weak self] in if self?.wake.modelProcess === p { f() } }
        }
        DispatchQueue.global().async {
            guard (try? p.run()) != nil else {
                onMain { [weak self] in
                    self?.wake.modelProcess = nil
                    self?.wakeModel = .unavailable
                }
                return
            }
            var buffer = Data()
            while case let d = out.fileHandleForReading.availableData, !d.isEmpty {
                buffer.append(d)
                while let nl = buffer.firstIndex(of: 10) {
                    let line = String(decoding: buffer[..<nl], as: UTF8.self)
                    buffer.removeSubrange(...nl)
                    if let st = WakeModelState.parse(line) { onMain { [weak self] in self?.wakeModel = st } }
                }
            }
            p.waitUntilExit()
            let ok = p.terminationStatus == 0
            onMain { [weak self] in
                guard let self else { return }
                self.wake.modelProcess = nil
                if case .downloading = self.wakeModel, !ok { self.wakeModel = .failed("The download stopped.") }
                if case .failed(let why) = self.wakeModel { self.wakeError = why }
                // Turned on before the model was here: fetch it once by itself.
                if self.wakeOn, self.wakeModel == .missing, !self.wake.autoInstalled, action == ["status"] {
                    self.wake.autoInstalled = true
                    self.installWakeModel()
                    return
                }
                self.syncWake()
            }
        }
    }

    /// Who gets the audio after the name, in plain words (S22).
    var wakeAudioLine: String {
        if voiceKeptLocal || voiceStaysLocal {
            return "After the name, what you say is turned into text on this Mac. Only the text goes to your model. Before the name, nothing leaves this Mac."
        }
        return "After the name, up to \(WakeWord.requestSeconds) seconds of what the microphone hears are sent over the internet to a speech-to-text service, a video or a call playing nearby included. Before the name, nothing leaves this Mac."
    }
}
