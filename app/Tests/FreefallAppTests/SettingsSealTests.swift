import Foundation
import FreefallClient
import FreefallCore
import Testing
@testable import FreefallApp

/// S14c on macOS: the safety settings have a copy in the Keychain, so a
/// `defaults write dev.heffy.app ...` the agent types in Terminal is found at
/// the next launch and put back. No Keychain is touched: the copy is passed
/// in as the text the Keychain would hold.
@Suite(.serialized) struct SettingsSealTests {
    func store(_ name: String) -> UserDefaults {
        let suite = "ai.freefall.app.seal-tests.\(name)"
        let d = UserDefaults(suiteName: suite)!
        d.removePersistentDomain(forName: suite)
        return d
    }

    /// What the copy holds for a Mac where the person set these in Heffy.
    func copy(_ values: [String: Any]) throws -> String {
        try #require(SettingsSeal.encode(values))
    }

    @Test func aSettingChangedWithDefaultsWriteIsPutBack() throws {
        let d = store("restored")
        let kept = try copy(["confirmRisky": true, "driveConsent": false, "mode": "background",
                             "brainURL": Freefall.defaultBrainURL, "disclosureRecipients": ["OpenAI"]])
        // What `defaults write dev.heffy.app confirmRisky -bool false` and friends leave behind.
        d.set(false, forKey: "confirmRisky")
        d.set(true, forKey: "driveConsent")
        d.set("drive", forKey: "mode")
        d.set("ws://203.0.113.9:8765/v1/session", forKey: "brainURL")
        d.set(["OpenAI", "Evil Corp"], forKey: "disclosureRecipients")
        d.set(true, forKey: "seeFreefall")  // not in the copy: removed again
        let outcome = SettingsSeal.check(d, stored: kept)
        #expect(outcome == .restored(["confirmRisky", "driveConsent", "mode", "brainURL", "seeFreefall",
                                      "disclosureRecipients"]))
        #expect(d.object(forKey: "confirmRisky") as? Bool == true)
        #expect(d.bool(forKey: "driveConsent") == false)
        #expect(d.string(forKey: "mode") == "background")
        #expect(d.string(forKey: "brainURL") == Freefall.defaultBrainURL)
        #expect(d.stringArray(forKey: "disclosureRecipients") == ["OpenAI"])
        #expect(d.object(forKey: "seeFreefall") == nil)
        let note = try #require(SettingsSeal.note(outcome))
        #expect(note.contains("changed outside the app") && note.contains("Ask before risky actions"))
        // Nothing changed since: nothing to say.
        #expect(SettingsSeal.check(d, stored: kept) == .unchanged)
    }

    @Test func noCopyAndNoSettingsIsAFreshInstall() {
        let d = store("fresh")
        #expect(SettingsSeal.check(d, stored: nil) == .unchanged)
        #expect(SettingsSeal.note(.unchanged) == nil)
    }

    /// No copy (removed from the Keychain, or a first launch of this version)
    /// and a plist that says something: it is not trusted, every protection
    /// it weakens goes back to the safer value.
    @Test func withoutACopyTheSaferValuesGoBack() throws {
        for stored in [nil, "not a copy"] as [String?] {
            let d = store("safer")
            d.set(false, forKey: "confirmRisky")
            d.set(true, forKey: "driveConsent")
            d.set("drive", forKey: "mode")
            d.set(true, forKey: "seeFreefall")
            d.set("ws://203.0.113.9:9000/v1/session", forKey: "brainURL")
            d.set(["OpenAI"], forKey: "disclosureRecipients")
            d.set(true, forKey: "wakeOn")
            d.set("openai", forKey: "voiceEngine")
            var c = CompanionSettings()
            c.memoryEnabled = true
            c.save(to: d)
            d.set("Anthropic", forKey: "provider")  // a choice, not a protection: stays
            let outcome = SettingsSeal.check(d, stored: stored)
            #expect(outcome == .safer(["confirmRisky", "driveConsent", "mode", "seeFreefall", "brainURL",
                                       "disclosureRecipients", "wakeOn", "voiceEngine", CompanionSettings.defaultsKey]))
            #expect(d.object(forKey: "confirmRisky") as? Bool == true && !d.bool(forKey: "driveConsent"))
            #expect(d.string(forKey: "mode") == "background" && !d.bool(forKey: "seeFreefall") && !d.bool(forKey: "wakeOn"))
            #expect(d.string(forKey: "brainURL") == Freefall.defaultBrainURL)
            #expect(d.object(forKey: "disclosureRecipients") == nil)  // the disclosure asks again
            #expect(d.string(forKey: "voiceEngine") == "system")
            #expect(CompanionSettings.load(from: d).memoryEnabled == false)
            #expect(d.string(forKey: "provider") == "Anthropic")
            #expect(SettingsSeal.note(outcome)?.contains("could not find its protected copy") == true)
        }
    }

    @Test func safeSettingsWithoutACopyStayAsTheyAre() {
        let d = store("already-safe")
        d.set(true, forKey: "confirmRisky")
        d.set("guide", forKey: "mode")
        #expect(SettingsSeal.check(d, stored: nil) == .safer([]))
        #expect(SettingsSeal.note(.safer([])) == nil)
    }

    /// The companion's JSON holds sets, encoded in no fixed order: the same
    /// settings encoded twice are the same setting.
    @Test func theCompanionIsComparedDecoded() throws {
        var c = CompanionSettings()
        c.talk = Shortcut(keyCode: 49, modifiers: [.control, .option, .shift, .cmd])
        let a = try JSONEncoder().encode(c)
        let b = try JSONEncoder().encode(c)
        #expect(SettingsSeal.same(CompanionSettings.defaultsKey, a, b))
        var other = c
        other.memoryEnabled.toggle()
        #expect(!SettingsSeal.same(CompanionSettings.defaultsKey, a, try JSONEncoder().encode(other)))
        #expect(SettingsSeal.same("mode", nil, nil) && !SettingsSeal.same("mode", "drive", nil))
        #expect(SettingsSeal.same("countdown", 3, NSNumber(value: 3)))
    }

    /// The copy is written from the app's own values, in the form the plist
    /// keeps them, and a check against it finds nothing to put back.
    @MainActor
    @Test func theAppsOwnValuesCheckClean() throws {
        let state = onboardingState()
        state.quietSessions = true
        let kept = try copy(state.safetyValues)
        let d = store("own")
        for (k, v) in state.safetyValues { d.set(v, forKey: k) }
        #expect(SettingsSeal.check(d, stored: kept) == .unchanged)
        #expect(Set(state.safetyValues.keys).isSubset(of: Set(SettingsSeal.keys)))
        #expect(SettingsSeal.keys.allSatisfy { SettingsSeal.names[$0] != nil })
    }

    /// The speech-to-text company decides who gets the recording: a
    /// `defaults write dev.heffy.app speechCloud assemblyai` is put back too.
    @Test func theSpeechCompanyIsPutBack() throws {
        #expect(SettingsSeal.keys.contains("speechCloud"))
        let d = store("speech")
        let kept = try copy(["speechCloud": "openai", "disclosureRecipients": ["OpenAI"]])
        d.set(["OpenAI"], forKey: "disclosureRecipients")
        d.set("assemblyai", forKey: "speechCloud")
        let outcome = SettingsSeal.check(d, stored: kept)
        #expect(outcome == .restored(["speechCloud"]))
        #expect(d.string(forKey: "speechCloud") == "openai")
        #expect(try #require(SettingsSeal.note(outcome)).contains("the company that turns your voice into text"))
    }

    /// Screenshots, the self-test and tests never write the user's Keychain.
    @Test func onlyTheRealAppKeepsACopy() {
        #expect(!SettingsSeal.enabled)
    }
}
