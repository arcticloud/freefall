import Foundation

/// Where to get each API key, in one table: every "get a key" link in the app
/// (Settings, onboarding) reads it, so a referral link is a one-line change.
/// The README has the same table; Windows has its own (clients/windows-app).
public enum KeyLinks {
    /// OWNER: paste your AssemblyAI referral link here (assemblyai.com/referral:
    /// the new account gets $100 in credits). Empty = the plain sign-up page.
    public static let assemblyAIReferral = ""

    /// Brain vendor prefix -> the page where that company hands out keys.
    static let pages: [String: String] = [
        "openrouter": "https://openrouter.ai/keys",
        "openai": "https://platform.openai.com/api-keys",
        "anthropic": "https://console.anthropic.com/settings/keys",
        "gemini": "https://aistudio.google.com/apikey",
        "deepseek": "https://platform.deepseek.com/api_keys",
        "groq": "https://console.groq.com/keys",
        "assemblyai": "https://www.assemblyai.com/dashboard/signup",
    ]

    /// The only hosts these links may point at (a referral link included).
    public static let hosts: Set<String> = [
        "openrouter.ai", "platform.openai.com", "console.anthropic.com", "aistudio.google.com",
        "platform.deepseek.com", "console.groq.com", "www.assemblyai.com", "assemblyai.com",
    ]

    public static var vendors: [String] { pages.keys.sorted() }

    /// The key page for a vendor, the referral link where one is set; nil
    /// for a vendor that needs no key.
    public static func url(vendor: String) -> URL? {
        let v = vendor.lowercased()
        let raw = v == "assemblyai" && !assemblyAIReferral.isEmpty ? assemblyAIReferral : pages[v]
        guard let raw, let u = URL(string: raw), allowed(u) else { return nil }
        return u
    }

    /// https on one of `hosts`, exactly; a query string is fine (a referral code).
    public static func allowed(_ url: URL) -> Bool {
        guard url.scheme == "https", let host = url.host?.lowercased(), url.user == nil, url.password == nil,
              url.port == nil else { return false }
        return hosts.contains(host)
    }

    /// "openrouter.ai/keys": host and path, for running text (no query).
    public static func shown(vendor: String) -> String? {
        guard let u = url(vendor: vendor), let host = u.host else { return nil }
        let path = u.path == "/" ? "" : u.path
        return host.replacingOccurrences(of: "www.", with: "") + path
    }

    /// A sentence with markdown links in it, for Text: the links are live.
    /// (Text(LocalizedStringKey(...)) of an interpolated string would show the
    /// brackets instead: the interpolation becomes a format argument.)
    public static func linked(_ text: String) -> AttributedString {
        (try? AttributedString(markdown: text, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)))
            ?? AttributedString(text)
    }

    /// "[openrouter.ai/keys](https://openrouter.ai/keys)" for a Text that links it.
    public static func markdown(vendor: String) -> String? {
        guard let u = url(vendor: vendor), let shown = shown(vendor: vendor) else { return nil }
        return "[\(shown)](\(u.absoluteString))"
    }
}
