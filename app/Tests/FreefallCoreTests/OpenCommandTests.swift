import Foundation
import Testing
@testable import FreefallCore

/// `open "name"`: the line instant commands send for "open Safari" and
/// "open the Downloads folder" (src/freefall/instant.py).
@Suite struct OpenCommandTests {
    @Test func parses() throws {
        #expect(CommandParser.parse("open \"Safari\"")?.command == .open(target: "Safari"))
        #expect(CommandParser.parse("open \"~/Projects\"")?.command == .open(target: "~/Projects"))
        #expect(CommandParser.parse("open \"\"")?.command == nil)
        #expect(CommandParser.parse("Open the app and click Send") == nil)  // prose
        let c = Command.open(target: "Safari")
        #expect(c.verb == "open" && c.isMutating && c.point == nil)
        var held = HeldState()
        #expect(try EventPlanner.plan(c, mapping: nil, held: &held).isEmpty)  // no input events
    }

    let home = "/Homes/me"
    let folders: Set<String> = ["/Homes/me", "/Homes/me/Downloads", "/Homes/me/Desktop", "/Homes/me/Projects", "/Applications"]
    let apps: [String: [String]] = [
        "/Applications": ["Safari.app", "Visual Studio Code.app", "Notes.txt"],
        "/System/Applications": ["System Settings.app", "Notes.app"],
        "/System/Applications/Utilities": ["Terminal.app"],
    ]

    func resolve(_ name: String) -> OpenTarget? {
        OpenTarget.resolve(name, home: home, isFolder: { folders.contains($0) }, list: { apps[$0] ?? [] })
    }

    @Test func resolvesFoldersAndApps() {
        #expect(resolve("downloads") == .folder(path: "/Homes/me/Downloads"))
        #expect(resolve("Desktop") == .folder(path: "/Homes/me/Desktop"))
        #expect(resolve("home") == .folder(path: "/Homes/me"))
        #expect(resolve("applications") == .folder(path: "/Applications"))
        #expect(resolve("~/Projects") == .folder(path: "/Homes/me/Projects"))
        #expect(resolve("~") == .folder(path: "/Homes/me"))
        #expect(resolve("safari") == .app(path: "/Applications/Safari.app"))
        #expect(resolve("visual studio code") == .app(path: "/Applications/Visual Studio Code.app"))
        #expect(resolve("System Settings") == .app(path: "/System/Applications/System Settings.app"))
        #expect(resolve("terminal.app") == .app(path: "/System/Applications/Utilities/Terminal.app"))
        #expect(resolve("Notes") == .app(path: "/System/Applications/Notes.app"))  // never Notes.txt
    }

    @Test func refusesFilesMissingThingsAndTraversal() {
        #expect(resolve("Nonexistent") == nil)
        #expect(resolve("") == nil)
        #expect(resolve("~/Projects/../../../etc") == nil)  // standardized, not a known folder
        #expect(resolve("/etc/passwd") == nil)  // only plain folders, never files
        #expect(resolve("~/Downloads/../Desktop") == .folder(path: "/Homes/me/Desktop"))
        #expect(resolve("Utilities/Terminal") == nil)  // app names have no slash
        #expect(resolve("~someone") == nil)
    }

    /// Heffy never opens itself, another copy, upstream Freefall or its
    /// brain (as the Windows app's OWN_APP), by path, bundle id or name.
    @Test func ownAppIsRefused() {
        let me = "/Applications/Heffy.app"
        #expect(OpenTarget.isOwnApp(path: me, bundleID: "dev.heffy.app", running: me))
        #expect(OpenTarget.isOwnApp(path: "/Users/me/Downloads/Heffy.app", bundleID: nil, running: me))
        #expect(OpenTarget.isOwnApp(path: "/Applications/Freefall.app", bundleID: "ai.freefall.app", running: me))
        #expect(OpenTarget.isOwnApp(path: "/Applications/Renamed.app", bundleID: "DEV.HEFFY.APP", running: me))
        #expect(OpenTarget.isOwnApp(path: me + "/Contents/Resources/brain/python/bin/python3", bundleID: nil, running: me))
        #expect(OpenTarget.isOwnApp(path: "/Applications/../Applications/heffy.app", bundleID: nil, running: ""))
        #expect(!OpenTarget.isOwnApp(path: "/Applications/Safari.app", bundleID: "com.apple.Safari", running: me))
        #expect(!OpenTarget.isOwnApp(path: "/Applications/Heffy Notes.app", bundleID: "com.example.notes", running: me))
        #expect(OpenTarget.ownAppRefused.hasPrefix("open_failed: "))
    }

    /// Its data folders, what is inside them and the folders that hold them
    /// are refused; the home folder and ordinary folders are not.
    @Test func ownDataFoldersAreRefused() {
        let h = "/Users/ann"
        for p in ["/Users/ann/.freefall", "/Users/ann/.freefall/memory.json", "/Users/ann/.config/freefall",
                  "/Users/ann/Library/Application Support/Heffy", "/Users/ann/Library/Application Support/heffy/brain.json",
                  "/Users/ann/Library/Application Support/Freefall/models", "/Users/ann/Library/Logs/Heffy/",
                  "/Users/ann/Library/Caches/dev.heffy.app", "/Users/ann/Library/Application Support",
                  "/Users/ann/Library", "/Users/ann/.config", "/Users/ann/Library/Preferences/dev.heffy.app.plist"] {
            #expect(OpenTarget.isOwnData(p, home: h), "\(p)")
        }
        for p in ["/Users/ann", "/Users/ann/Documents", "/Users/ann/Library/Application Support/Other",
                  "/Users/ann/Projects/Heffy", "/Users/ann/.freefall-old", "/Applications"] {
            #expect(!OpenTarget.isOwnData(p, home: h), "\(p)")
        }
    }
}
