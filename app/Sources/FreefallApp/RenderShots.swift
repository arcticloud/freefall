import AppKit
import FreefallClient
import FreefallCore
import SwiftUI

/// `FreefallApp --render-shots DIR`: the main windows to PNG, light and dark,
/// with the sample data of `--shot`. Each window is drawn off screen by the
/// app itself (`cacheDisplay`), so no Screen Recording permission, no screen
/// capture, no brain, no microphone and no Keychain read. CI uploads them so
/// the screens can be checked without a Mac (.github/workflows/heffy-macos.yml).
@MainActor
enum RenderShots {
    struct Shot {
        let name: String
        /// "popover", "settings", "history", "disclosure", "onboarding".
        let window: String
        var setup: (AppState) -> Void = { _ in }
    }

    static let shots: [Shot] = [
        Shot(name: "popover", window: "popover"),
        Shot(name: "popover-idle", window: "popover") { s in
            s.status = .off
            s.tasks = []
        },
        Shot(name: "settings-general", window: "settings") { $0.settingsPane = "General" },
        Shot(name: "settings-voice", window: "settings") { $0.settingsPane = "Voice" },
        Shot(name: "settings-models", window: "settings") { $0.settingsPane = "Models" },
        Shot(name: "settings-safety", window: "settings") { $0.settingsPane = "Safety" },
        Shot(name: "settings-shortcuts", window: "settings") { $0.settingsPane = "Shortcuts" },
        Shot(name: "settings-privacy", window: "settings") { $0.settingsPane = "Privacy" },
        Shot(name: "settings-about", window: "settings") { $0.settingsPane = "About" },
        Shot(name: "history", window: "history"),
        Shot(name: "disclosure", window: "disclosure"),
        Shot(name: "onboarding-voice", window: "onboarding-voice"),
    ]

    static func run(to dir: String) -> Never {
        Shots.isolateSettings()
        KeychainStore.service = "dev.heffy.render-shots"  // never the real keys
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        let out = URL(fileURLWithPath: dir, isDirectory: true)
        try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        var queue: [(Shot, String)] = []
        for theme in ["light", "dark"] { for s in shots { queue.append((s, theme)) } }
        var failed = 0
        func next() {
            guard !queue.isEmpty else {
                print("rendered \(shots.count * 2 - failed) of \(shots.count * 2) into \(out.path)")
                exit(failed == 0 ? 0 : 1)
            }
            let (shot, theme) = queue.removeFirst()
            app.appearance = NSAppearance(named: theme == "dark" ? .darkAqua : .aqua)
            let state = Shots.sample()
            Shots.resetSample(state)
            shot.setup(state)
            let w = window(shot.window, state: state)
            w.appearance = app.appearance
            w.setFrameOrigin(NSPoint(x: -20000, y: -20000))
            w.orderFrontRegardless()
            // Let SwiftUI lay out and draw (onAppear, the pane switch) first.
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.9) {
                let file = out.appendingPathComponent("\(shot.name)-\(theme).png")
                if png(w, to: file) { print(file.path) } else { failed += 1; print("failed \(file.path)") }
                w.orderOut(nil)
                Shots.keep.append(w)
                next()
            }
        }
        DispatchQueue.main.async { next() }
        app.run()
        exit(1)
    }

    static func window(_ name: String, state: AppState) -> NSWindow {
        switch name {
        case "popover":
            let host = NSHostingView(rootView: PopoverView(state: state)
                .background(P.surface)
                .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.popover))
                .overlay(RoundedRectangle(cornerRadius: Theme.Radius.popover).stroke(P.hairline, lineWidth: 0.5)))
            let w = NSWindow(contentRect: NSRect(origin: .zero, size: host.fittingSize), styleMask: [.borderless],
                             backing: .buffered, defer: false)
            w.isOpaque = false
            w.backgroundColor = .clear
            w.contentView = host
            return w
        case "onboarding-voice":
            let w = AppWindows.make("onboarding", state: state)
            w.contentViewController = NSHostingController(rootView: OnboardingView(state: state, flow: .walked(to: .voice)))
            w.titlebarAppearsTransparent = true
            w.titleVisibility = .hidden
            return w
        default:
            return AppWindows.make(name, state: state)
        }
    }

    /// The window's content as the app draws it, at the screen's scale.
    static func png(_ w: NSWindow, to url: URL) -> Bool {
        guard let v = w.contentView else { return false }
        v.layoutSubtreeIfNeeded()
        guard let rep = v.bitmapImageRepForCachingDisplay(in: v.bounds) else { return false }
        v.cacheDisplay(in: v.bounds, to: rep)
        guard let data = rep.representation(using: .png, properties: [:]) else { return false }
        return (try? data.write(to: url)) != nil
    }
}
