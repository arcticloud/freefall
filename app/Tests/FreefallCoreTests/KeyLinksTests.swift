import Foundation
import Testing
@testable import FreefallCore

@Suite struct KeyLinksTests {
    @Test func everyKeyPageIsHTTPSOnAnAllowedHost() {
        for vendor in KeyLinks.vendors {
            let url = KeyLinks.url(vendor: vendor)
            #expect(url != nil, "\(vendor)")
            if let url { #expect(KeyLinks.allowed(url), "\(url)") }
            // The table itself, before any referral link replaces an entry.
            if let raw = KeyLinks.pages[vendor], let u = URL(string: raw) { #expect(KeyLinks.allowed(u), "\(raw)") }
        }
        if !KeyLinks.assemblyAIReferral.isEmpty, let u = URL(string: KeyLinks.assemblyAIReferral) {
            #expect(KeyLinks.allowed(u), "the AssemblyAI referral link must be https on assemblyai.com")
        }
    }

    @Test func everyKeyTheAppStoresHasAKeyPage() {
        for p in BrainLaunch.providers where p.keyAccount != nil {
            #expect(KeyLinks.url(vendor: p.vendor) != nil, "\(p.name)")
        }
        for s in BrainLaunch.CloudSpeech.all { #expect(KeyLinks.url(vendor: s.id) != nil, "\(s.name)") }
    }

    @Test func theAllowlistIsExact() {
        #expect(!KeyLinks.allowed(URL(string: "http://console.groq.com/keys")!))
        #expect(!KeyLinks.allowed(URL(string: "https://console.groq.com.evil.example/keys")!))
        #expect(!KeyLinks.allowed(URL(string: "https://evil.assemblyai.com/x")!))
        #expect(!KeyLinks.allowed(URL(string: "https://user@console.groq.com/keys")!))
        #expect(KeyLinks.allowed(URL(string: "https://assemblyai.com/referral?code=abc")!))
    }

    @Test func linksReadAsHostAndPath() {
        #expect(KeyLinks.shown(vendor: "openrouter") == "openrouter.ai/keys")
        #expect(KeyLinks.markdown(vendor: "groq") == "[console.groq.com/keys](https://console.groq.com/keys)")
        #expect(BrainLaunch.provider(named: "OpenRouter").keyHint == "One key for many models: openrouter.ai/keys")
        #expect(KeyLinks.url(vendor: "ollama") == nil)
    }
}

@Suite struct KeyLinksTextTests {
    @Test func aLinkInASentenceIsALinkNotBrackets() {
        let text = KeyLinks.linked("Get one at \(KeyLinks.markdown(vendor: "groq")!). Kept in the Keychain.")
        #expect(String(text.characters) == "Get one at console.groq.com/keys. Kept in the Keychain.")
        #expect(text.runs.contains { $0.link == URL(string: "https://console.groq.com/keys") })
    }
}
