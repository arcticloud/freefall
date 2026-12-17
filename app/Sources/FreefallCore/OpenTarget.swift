import Foundation

/// An app, plain folder, web link or mail draft.
///
/// Pure: the file system is injected, so tests need no real apps. Paths
/// resolve only to existing plain folders (never a file, a package or a
/// program); names resolve to a well-known home folder ("downloads",
/// "desktop") or to `<name>.app` in the usual application folders,
/// case-insensitively. The client opens folders in Finder and apps with
/// NSWorkspace; nothing here launches anything.
public enum OpenTarget: Equatable, Sendable {
    case folder(path: String)
    case app(path: String)
    case link(url: URL, browser: URL?)

    public enum LinkError: String, Error {
        case scheme = "open_scheme_refused"
        case invalid = "open_invalid_url"
    }

    /// A refused scheme never falls through to an application lookup.
    public static func linkURL(_ name: String) throws -> URL? {
        let text = name.trimmingCharacters(in: .whitespaces)
        guard text.range(of: #"^[a-zA-Z][a-zA-Z0-9+.-]*:"#, options: .regularExpression) != nil else { return nil }
        let scheme = text.prefix { $0 != ":" }.lowercased()
        guard ["http", "https", "mailto"].contains(scheme) else { throw LinkError.scheme }
        guard text.count <= 200, !text.contains("\\"),
              let decoded = text.removingPercentEncoding,
              decoded.rangeOfCharacter(from: .controlCharacters) == nil,
              let url = URL(string: text, encodingInvalidCharacters: false),
              let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.user == nil, parts.password == nil else { throw LinkError.invalid }
        if scheme == "mailto" {
            guard parts.host == nil, parts.fragment == nil,
                  parts.percentEncodedPath.range(of: #"^[^@/:,;?&%]+@[\w.-]+$"#, options: .regularExpression) != nil,
                  (parts.queryItems ?? []).allSatisfy({ ["subject", "body"].contains($0.name.lowercased()) && $0.value != nil })
            else { throw LinkError.invalid }
        } else {
            guard let host = parts.percentEncodedHost, !host.isEmpty, !host.contains("%"),
                  parts.port.map({ (1...65535).contains($0) }) ?? true else { throw LinkError.invalid }
        }
        return url
    }

    /// Spoken folder names -> path under the home folder ("" = home itself),
    /// or an absolute path.
    public static let folders: [String: String] = [
        "home": "", "home folder": "", "desktop": "Desktop", "documents": "Documents", "downloads": "Downloads",
        "pictures": "Pictures", "music": "Music", "movies": "Movies", "public": "Public",
        "applications": "/Applications",
    ]

    // MARK: - Heffy itself (as the Windows app: open.rs OWN_APP, datadir.rs)

    /// `open` of this app, upstream Freefall, or the brain inside either.
    public static let ownAppRefused = "open_failed: Heffy does not open or bring forward itself or its brain"
    /// `open` of one of the data folders, anything inside one, or a folder that holds one.
    public static let ownDataRefused = "open_failed: Heffy does not open its own data folder"

    /// An app bundle that is Heffy (this copy or another), or upstream
    /// Freefall: the running bundle itself, a bundle with one of their
    /// identifiers, or one named Heffy.app or Freefall.app.
    public static func isOwnApp(path: String, bundleID: String?, running: String) -> Bool {
        let p = (path as NSString).standardizingPath.lowercased()
        let me = (running as NSString).standardizingPath.lowercased()
        if !me.isEmpty, p == me || p.hasPrefix(me + "/") { return true }
        if let id = bundleID?.lowercased(), Brand.ownBundleIDs.contains(id) { return true }
        let name = ((p as NSString).lastPathComponent as NSString).deletingPathExtension
        return (p as NSString).pathExtension == "app" && Brand.ownAppNames.contains(name)
    }

    /// The folders that hold Heffy's data, upstream Freefall's and the
    /// brain's (`~/.freefall`, `~/.config/freefall`): never opened, nor
    /// anything inside them.
    public static func ownDataFolders(home: String) -> [String] {
        let lib = home + "/Library"
        var out: [String] = []
        for base in ["Application Support", "Logs", "Caches"] {
            for name in [Brand.folder, "Freefall", Brand.bundleID, "ai.freefall.app"] { out.append("\(lib)/\(base)/\(name)") }
        }
        out += ["\(lib)/Preferences/\(Brand.bundleID).plist", "\(lib)/Preferences/ai.freefall.app.plist",
                home + "/.freefall", home + "/.config/freefall"]
        return out
    }

    /// The folders that hold them: refused themselves (from there a rename
    /// would take a data folder out of the list), not what else is inside.
    public static func ownDataParents(home: String) -> [String] {
        let lib = home + "/Library"
        return [lib, lib + "/Application Support", lib + "/Logs", lib + "/Caches", lib + "/Preferences", home + "/.config"]
    }

    /// `path` (already standardized, links resolved by the caller) is a data
    /// folder, inside one, or a folder that holds one. Case-insensitive, as
    /// the Mac's usual file system.
    public static func isOwnData(_ path: String, home: String) -> Bool {
        let p = norm(path)
        guard !p.isEmpty else { return false }
        if ownDataParents(home: home).map(norm).contains(p) { return true }
        return ownDataFolders(home: home).map(norm).contains { p == $0 || p.hasPrefix($0 + "/") }
    }

    static func norm(_ path: String) -> String {
        var p = (path as NSString).standardizingPath.lowercased()
        while p.count > 1, p.hasSuffix("/") { p.removeLast() }
        return p
    }

    public static func appDirectories(home: String) -> [String] {
        ["/Applications", "/Applications/Utilities", "/System/Applications", "/System/Applications/Utilities",
         home + "/Applications"]
    }

    /// - Parameters:
    ///   - isFolder: true when `path` is an existing plain folder (not a package).
    ///   - list: the entry names of a directory.
    public static func resolve(_ name: String, home: String, isFolder: (String) -> Bool,
                               list: (String) -> [String]) -> OpenTarget? {
        let n = name.trimmingCharacters(in: .whitespaces)
        guard !n.isEmpty, !n.contains("\0") else { return nil }
        if n.hasPrefix("/") || n == "~" || n.hasPrefix("~/") {
            let raw = n.hasPrefix("~") ? home + n.dropFirst() : n
            let path = (raw as NSString).standardizingPath
            return isFolder(path) ? .folder(path: path) : nil
        }
        let low = n.lowercased()
        if let sub = folders[low] {
            let path = sub.hasPrefix("/") ? sub : sub.isEmpty ? home : home + "/" + sub
            if isFolder(path) { return .folder(path: path) }
        }
        guard !n.contains("/") else { return nil }
        let want = low.hasSuffix(".app") ? low : low + ".app"
        for dir in appDirectories(home: home) {
            if let hit = list(dir).first(where: { $0.lowercased() == want }) { return .app(path: dir + "/" + hit) }
        }
        return nil
    }
}
