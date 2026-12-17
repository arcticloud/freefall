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
        /// Scroll the window's scroll views to their end before the picture.
        var scrollToEnd = false
        var setup: (AppState) -> Void = { _ in }
    }

    static let shots: [Shot] = [
        Shot(name: "popover", window: "popover"),
        Shot(name: "popover-idle", window: "popover") { s in
            s.status = .off
            s.tasks = []
        },
        Shot(name: "settings-general", window: "settings") { $0.settingsPane = "General"; $0.label = .idle },
        Shot(name: "settings-voice", window: "settings") { $0.settingsPane = "Voice"; $0.label = .idle },
        Shot(name: "settings-models", window: "settings") { $0.settingsPane = "Models"; $0.label = .idle },
        Shot(name: "settings-safety", window: "settings") { $0.settingsPane = "Safety"; $0.label = .idle },
        Shot(name: "settings-shortcuts", window: "settings") { $0.settingsPane = "Shortcuts"; $0.label = .idle },
        Shot(name: "settings-privacy", window: "settings") { $0.settingsPane = "Privacy"; $0.label = .idle },
        Shot(name: "settings-about", window: "settings") { $0.settingsPane = "About"; $0.label = .idle },
        Shot(name: "settings-locked", window: "settings") { $0.settingsPane = "Safety"; $0.label = .working },
        Shot(name: "history", window: "history"),
        Shot(name: "disclosure", window: "disclosure"),
        Shot(name: "onboarding-voice", window: "onboarding-voice"),
        Shot(name: "onboarding-voice-end", window: "onboarding-voice", scrollToEnd: true),
        Shot(name: "popover-wake-listening", window: "popover") { s in
            s.quietSessions = true  // no brain tool runs for the model status
            s.label = .idle  // the wake word is not turned on while settings are locked
            s.wakeOn = true
            s.wakeModel = .ready
            s.wakeListening = true
            s.wakeHeardAs = ["HEH-fee"]
        },
        Shot(name: "settings-voice-wake-on", window: "wake-section") { s in
            s.quietSessions = true
            s.label = .idle
            s.wakeOn = true
            s.wakeModel = .ready
            s.wakeListening = true
            s.wakeHeardAs = ["HEH-fee"]
        },
        Shot(name: "settings-voice-wake-off", window: "wake-section") { s in
            s.quietSessions = true
            s.wakeModel = .missing
        },
        // Settings > Voice > Speech recognition with each cloud service: no
        // key saved yet (the field to paste it), and a saved one.
        Shot(name: "settings-voice-speech-assemblyai", window: "speech-section") { s in
            s.speechModel = ""
            s.speechCloud = "assemblyai"
            s.keyIsSaved = { _ in false }
        },
        Shot(name: "settings-voice-speech-groq", window: "speech-section") { s in
            s.speechModel = ""
            s.speechCloud = "groq"
            s.keyIsSaved = { $0 == "GROQ_API_KEY" }
        },
        Shot(name: "settings-voice-speech-openai", window: "speech-section") { s in
            s.speechModel = ""
            s.speechCloud = "openai"
            s.keyIsSaved = { $0 == "OPENAI_API_KEY" }
        },
        Shot(name: "onboarding-voice-assemblyai", window: "onboarding-voice", scrollToEnd: true) { s in
            s.speechModel = ""
            s.speechCloud = "assemblyai"
            s.keyIsSaved = { _ in false }
        },
        Shot(name: "confirm-pill-wake", window: "confirm-wake"),
        Shot(name: "confirm-pill-long", window: "confirm-long"),
    ]

    static func run(to dir: String) -> Never {
        Shots.isolateSettings()
        KeychainStore.service = "dev.heffy.render-shots"  // never the real keys
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        let out = URL(fileURLWithPath: dir, isDirectory: true)
        try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        // HEFFY_SHOTS_SKIP=history,...: windows a runner cannot draw (the
        // Intel image has no Metal device for the History window).
        let skip = Set((ProcessInfo.processInfo.environment["HEFFY_SHOTS_SKIP"] ?? "").split(separator: ",").map(String.init))
        let shots = Self.shots.filter { !skip.contains($0.window) }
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
                if shot.scrollToEnd, let v = w.contentView { scrollToEnd(v) }
                DispatchQueue.main.asyncAfter(deadline: .now() + (shot.scrollToEnd ? 0.5 : 0)) {
                    let file = out.appendingPathComponent("\(shot.name)-\(theme).png")
                    if png(w, to: file) { print(file.path) } else { failed += 1; print("failed \(file.path)") }
                    w.orderOut(nil)
                    Shots.keep.append(w)
                    next()
                }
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
        case "wake-section":
            // The Wake word section of Settings > Voice as it sits in the pane.
            return hosted(Form { WakeWordSection(state: state) }.formStyle(.grouped).frame(width: 520).fixedSize())
        case "speech-section":
            // Settings > Voice > Speech recognition as it sits in the pane.
            return hosted(Form { SpeechRecognitionSection(state: state, models: SpeechModels(preview: SpeechInstall())) }
                .formStyle(.grouped).frame(width: 520).fixedSize())
        case "confirm-wake":
            return hosted(ConfirmPill(summary: "Heard: open my calendar and add lunch with Anna on Friday", remaining: 8, total: 10,
                                      wake: true, onApprove: { _ in }, onCancel: {}).padding(20))
        case "confirm-long":
            return hosted(ConfirmPill(summary: "Send the email to the whole team with the quarterly report attached", remaining: 3,
                                      total: 3, detail: "Send the email \u{201C}Q3 report\u{201D} to team@example.com with report-q3.pdf",
                                      onApprove: { _ in }, onCancel: {}).padding(20))
        default:
            return AppWindows.make(name, state: state)
        }
    }

    /// Every scroll view under `v`, scrolled to its end (the bottom).
    static func scrollToEnd(_ v: NSView) {
        if let sv = v as? NSScrollView, let doc = sv.documentView {
            let room = max(0, doc.bounds.height - sv.contentView.bounds.height)
            sv.contentView.scroll(to: NSPoint(x: sv.contentView.bounds.origin.x, y: doc.isFlipped ? room : 0))
            sv.reflectScrolledClipView(sv.contentView)
        }
        for sub in v.subviews { scrollToEnd(sub) }
    }

    static func hosted<V: View>(_ view: V) -> NSWindow {
        let host = NSHostingView(rootView: view.background(P.surface))
        let w = NSWindow(contentRect: NSRect(origin: .zero, size: host.fittingSize), styleMask: [.borderless],
                         backing: .buffered, defer: false)
        w.contentView = host
        return w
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
