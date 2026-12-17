import FreefallClient
import FreefallCore
import SwiftUI

/// Settings > Voice: call Heffy by name. Off by default; the microphone opens
/// for the name only once the brain on this Mac answers that it listens for it.
struct WakeWordSection: View {
    @ObservedObject var state: AppState
    @ViewState var draftName = ""

    var body: some View {
        Section(header: FormHeader("Wake word")) {
            Toggle(isOn: $state.wakeOn) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Listen for a name")
                    Text("Say the name, then what you want, with no keys held. Off by default. Before the name, the sound stays on this Mac: a small model here listens for the name only.")
                        .font(T.callout).foregroundStyle(P.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            LabeledContent("Name") {
                TextField("Name", text: $draftName, prompt: Text(WakeWord.defaultName))
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .multilineTextAlignment(.leading)
                    .frame(width: 160)
                    .onSubmit(applyName)
                    .accessibilityLabel("Wake word name")
            }
            if let why = WakeWordSection.problem(draftName) {
                Text(why).font(T.callout).foregroundStyle(.red)
            } else if draftName.trimmingCharacters(in: .whitespaces) != state.wakeName {
                Button("Use this name", action: applyName)
            }
            Picker("Sensitivity", selection: $state.wakeSensitivity) {
                ForEach(WakeSensitivity.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            Toggle("Play a sound when Heffy hears its name", isOn: $state.wakeChime)
            modelRow
            if state.wakeOn {
                Text(status).font(T.callout).foregroundStyle(statusColor)
                    .fixedSize(horizontal: false, vertical: true)
                Text(state.wakeAudioLine).font(T.callout).foregroundStyle(P.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                Text("A request heard after the name never runs a key-press command right away. When something was playing on this Mac, or Heffy cannot tell, it shows what it heard and waits for your click.")
                    .font(T.callout).foregroundStyle(P.ink2)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .onAppear {
            draftName = state.wakeName
            state.refreshWakeModel()
        }
    }

    static func problem(_ name: String) -> String? {
        if case .failure(let p) = WakeWord.check(name) { return p.message }
        return nil
    }

    func applyName() {
        guard case .success(let name) = WakeWord.check(draftName) else { return }
        draftName = name
        if state.wakeName != name { state.wakeName = name }
    }

    @ViewBuilder var modelRow: some View {
        LabeledContent("Model") {
            HStack(spacing: 8) {
                switch state.wakeModel {
                case .checking:
                    ProgressView().controlSize(.small)
                case .unavailable:
                    Text("Not in this brain").foregroundStyle(P.ink2)
                case .missing:
                    Text("About 60 MB").font(T.caption).foregroundStyle(P.ink3)
                    Button("Download") { state.installWakeModel() }
                case .downloading(let p):
                    ProgressView(value: p).frame(width: 110)
                    Text("\(Int(p * 100)) %").font(T.mono.monospacedDigit()).foregroundStyle(P.ink2)
                    Button("Cancel") { state.cancelWakeModel() }
                case .ready:
                    Text("On this Mac").foregroundStyle(P.landed)
                    Button("Remove") { state.removeWakeModel() }
                case .failed:
                    Button("Try again") { state.installWakeModel() }
                }
            }
        }
        if case .unavailable = state.wakeModel {
            Text("The wake word needs the brain from the Heffy disk image (Python 3.12 or 3.13 with sherpa-onnx).")
                .font(T.callout).foregroundStyle(P.ink2)
        }
    }

    var status: String {
        if let why = state.wakeError { return why }
        if state.wakePaused { return "Paused while the screen is locked." }
        if state.wakeHeard { return "Heard the name. Listening to your request." }
        if state.wakeListening {
            let heard = state.wakeHeardAs.isEmpty ? "" : " (heard as \(state.wakeHeardAs.joined(separator: ", ")))"
            return "Listening for \u{201C}\(state.wakeName)\u{201D}\(heard)."
        }
        if state.wakeModel != .ready { return "Download the model to start listening." }
        if state.status != .connected { return "Starts listening once Heffy is connected to its brain." }
        if state.listening || state.live { return "Paused while the talk keys or Live use the microphone." }
        return "Starting."
    }

    var statusColor: Color {
        state.wakeError != nil ? .red : (state.wakeListening ? P.landed : P.ink2)
    }
}
