import Foundation
import FreefallClient
import FreefallCore

/// The safety settings, kept where `defaults write` cannot reach them (S14c,
/// as Windows does in Credential Manager, seal.rs).
///
/// Heffy's settings live in `~/Library/Preferences/dev.heffy.app.plist`, which
/// the agent could change from Terminal (`defaults write dev.heffy.app
/// confirmRisky -bool false`) without touching a Heffy window. So the values
/// of every setting that changes what Heffy does, what it sends and to whom,
/// and what the person sees of it are also kept in the login Keychain (the
/// generic password `SETTINGS_SAFETY` of Heffy's service), and that copy is
/// only ever written from the values the app itself holds.
///
/// At launch, before the settings are read:
/// - the Keychain copy wins. A setting the plist says otherwise was changed
///   outside Heffy: the copy's value is put back and the popover names it.
/// - no copy (first launch of this version, or removed from the Keychain) or
///   one that cannot be read: a plist with none of these settings is a fresh
///   install and needs nothing. Otherwise the plist is not trusted: the safer
///   value goes back for each setting that weakens a protection, and the
///   popover names them. They can be turned on again in Settings, by hand.
/// While the app runs, every change the app makes is written to the copy and
/// the plist together, so a value written into the plist meanwhile never
/// becomes the protected one.
enum SettingsSeal {
    /// The Keychain account of the copy, under KeychainStore.service.
    static let account = "SETTINGS_SAFETY"

    /// The UserDefaults keys of the safety settings.
    static let keys: [String] = [
        "confirmRisky", "driveConsent", "mode", "provider", "model", "brainURL", "autoStartBrain", "seeFreefall",
        "captureMode", "privateApp", "disclosureRecipients", "liveProvider", "voiceLocal", "speechModel",
        "speechCloud", "voiceOn", "voiceEngine", "showBuddy", "countdown", "drawingOn", "wakeOn", "wakeName",
        "wakeSensitivity", "wakeChime", CompanionSettings.defaultsKey,
    ]

    /// What the popover calls each setting.
    static let names: [String: String] = [
        "confirmRisky": "Ask before risky actions", "driveConsent": "Allow Drive mode", "mode": "the mode",
        "provider": "the model's company", "model": "the model", "brainURL": "the brain URL",
        "autoStartBrain": "Start the brain automatically", "seeFreefall": "Let the model see Heffy",
        "captureMode": "what is captured", "privateApp": "the app Private mode shares",
        "disclosureRecipients": "who you agreed to send your screen to", "liveProvider": "the Live model",
        "voiceLocal": "Voice stays on this Mac", "speechModel": "the speech model",
        "speechCloud": "the company that turns your voice into text", "voiceOn": "Spoken replies",
        "voiceEngine": "the voice for spoken replies", "showBuddy": "Show the companion",
        "countdown": "the confirmation countdown", "drawingOn": "Drawings", "wakeOn": "the wake word",
        "wakeName": "the wake word's name", "wakeSensitivity": "the wake word's sensitivity",
        "wakeChime": "the wake word's chime", CompanionSettings.defaultsKey: "shortcuts, microphone and memory",
    ]

    // MARK: The copy

    static func encode(_ values: [String: Any]) -> String? {
        let plain = values.filter { keys.contains($0.key) }
        guard let d = try? PropertyListSerialization.data(fromPropertyList: plain, format: .binary, options: 0) else { return nil }
        return d.base64EncodedString()
    }

    static func decode(_ text: String?) -> [String: Any]? {
        guard let text, let d = Data(base64Encoded: text),
              let v = try? PropertyListSerialization.propertyList(from: d, options: [], format: nil) as? [String: Any]
        else { return nil }
        return v
    }

    /// Whether two stored values of `key` are the same setting. The
    /// companion's JSON is compared decoded: its shortcut modifiers are a
    /// set, encoded in no fixed order.
    static func same(_ key: String, _ a: Any?, _ b: Any?) -> Bool {
        switch (a, b) {
        case (nil, nil): return true
        case (nil, _), (_, nil): return false
        default: break
        }
        if key == CompanionSettings.defaultsKey, let x = a as? Data, let y = b as? Data {
            let dec = JSONDecoder()
            if let cx = try? dec.decode(CompanionSettings.self, from: x),
               let cy = try? dec.decode(CompanionSettings.self, from: y) { return cx == cy }
        }
        return (a as? NSObject)?.isEqual(b) ?? false
    }

    // MARK: Launch

    enum Outcome: Equatable {
        /// The plist matches the copy, or a fresh install with nothing to check.
        case unchanged
        /// Settings changed outside Heffy, put back from the copy.
        case restored([String])
        /// No copy to trust: these went back to their safer value.
        case safer([String])
    }

    /// Checks `d` against the copy (`stored`: what the Keychain held, nil
    /// when nothing could be read) and puts the protected values back in `d`.
    static func check(_ d: UserDefaults, stored: String?) -> Outcome {
        if let copy = decode(stored) {
            var changed: [String] = []
            for k in keys where !same(k, d.object(forKey: k), copy[k]) {
                changed.append(k)
                d.set(copy[k], forKey: k)  // nil removes it, as the app does
            }
            return changed.isEmpty ? .unchanged : .restored(changed)
        }
        guard keys.contains(where: { d.object(forKey: $0) != nil }) else { return .unchanged }  // a fresh install
        return .safer(makeSafer(d))
    }

    /// The safer value of every setting that weakens a protection, written
    /// to `d`; returns the keys it changed. Consent goes, so the disclosure
    /// asks again before anything is sent.
    static func makeSafer(_ d: UserDefaults) -> [String] {
        var changed: [String] = []
        func put(_ key: String, _ value: Any?, when differs: Bool) {
            guard differs else { return }
            d.set(value, forKey: key)
            changed.append(key)
        }
        put("confirmRisky", true, when: d.object(forKey: "confirmRisky") as? Bool == false)
        put("driveConsent", false, when: d.bool(forKey: "driveConsent"))
        put("mode", InputMode.background.rawValue, when: d.string(forKey: "mode") == InputMode.drive.rawValue)
        put("seeFreefall", false, when: d.bool(forKey: "seeFreefall"))
        let url = d.string(forKey: "brainURL")
        put("brainURL", Freefall.defaultBrainURL,
            when: url != nil && url != Freefall.defaultBrainURL && url != Freefall.previousDefaultBrainURL)
        put("disclosureRecipients", nil, when: d.object(forKey: "disclosureRecipients") != nil)
        put("wakeOn", false, when: d.bool(forKey: "wakeOn"))
        put("voiceEngine", SpeechSettings.Engine.system.rawValue,
            when: (d.string(forKey: "voiceEngine") ?? SpeechSettings.Engine.system.rawValue) != SpeechSettings.Engine.system.rawValue)
        if let data = d.data(forKey: CompanionSettings.defaultsKey),
           var c = try? JSONDecoder().decode(CompanionSettings.self, from: data), c.memoryEnabled {
            c.memoryEnabled = false
            c.save(to: d)
            changed.append(CompanionSettings.defaultsKey)
        }
        return changed
    }

    /// The popover's line for a launch outcome, or nil.
    static func note(_ outcome: Outcome) -> String? {
        func list(_ ks: [String]) -> String { ks.map { names[$0] ?? $0 }.joined(separator: ", ") }
        switch outcome {
        case .unchanged: return nil
        case .restored(let ks):
            return "Heffy's safety settings were changed outside the app, so it put them back: \(list(ks))."
        case .safer(let ks):
            if ks.isEmpty { return nil }
            return "Heffy could not find its protected copy of your safety settings, so it used the safer value of: "
                + "\(list(ks)). Turn them on again in Settings if you want them."
        }
    }

    // MARK: Live

    /// Only the real app keeps a copy: screenshots, the self-test and tests
    /// never touch the user's Keychain.
    static var enabled = false
    /// The launch's line for the popover, until the app state takes it.
    static var launchNote: String?
    private static var lastSaved: [String: Any]?

    /// At launch, before AppState reads the settings.
    static func launch(_ d: UserDefaults = .standard) {
        enabled = true
        let outcome = check(d, stored: KeychainStore.read(account: account))
        launchNote = note(outcome)
        if outcome != .unchanged { NSLog("Heffy: safety settings at launch: %@", String(describing: outcome)) }
    }

    /// Writes the app's own values to the copy and to the plist, when they
    /// changed since the last write.
    static func save(_ values: [String: Any], to d: UserDefaults) {
        guard enabled else { return }
        if let last = lastSaved, keys.allSatisfy({ same($0, last[$0], values[$0]) }) { return }
        guard let text = encode(values), KeychainStore.save(text, account: account) else {
            NSLog("Heffy: could not keep the safety settings' copy in the Keychain")
            return
        }
        lastSaved = values
        for k in keys where !same(k, d.object(forKey: k), values[k]) { d.set(values[k], forKey: k) }
    }
}

extension AppState {
    /// The safety settings as the app holds them, in the form UserDefaults keeps them.
    var safetyValues: [String: Any] {
        var v: [String: Any] = [
            "confirmRisky": confirmRisky, "driveConsent": driveConsent, "mode": mode.rawValue, "provider": provider,
            "model": model, "brainURL": brainURL, "autoStartBrain": autoStartBrain, "seeFreefall": letModelSeeFreefall,
            "captureMode": captureMode.rawValue, "privateApp": privateApp, "liveProvider": liveProvider,
            "voiceLocal": voiceLocal, "speechModel": speechModel, "speechCloud": speechCloud, "voiceOn": voiceOn,
            "voiceEngine": voiceEngine.rawValue,
            "showBuddy": showBuddy, "countdown": countdown, "drawingOn": drawingOn, "wakeOn": wakeOn,
            "wakeName": wakeName, "wakeSensitivity": wakeSensitivity.rawValue, "wakeChime": wakeChime,
        ]
        if let r = consent.stored { v["disclosureRecipients"] = r }
        if let c = try? JSONEncoder().encode(companion) { v[CompanionSettings.defaultsKey] = c }
        return v
    }

    /// Keep the copy in step with the app's own values.
    func sealSafetySettings() { SettingsSeal.save(safetyValues, to: defaults) }
}
