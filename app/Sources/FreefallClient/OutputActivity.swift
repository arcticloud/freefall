import CoreAudio
import Foundation
import FreefallCore

/// Where the app reads whether other programs play sound (S17). Replaced in tests.
public protocol WakeSoundSource: AnyObject {
    /// The wake stream opened: start sampling.
    func start()
    func stop()
    /// Samples since `since` (monotonic seconds); nil while not sampling.
    func samples(since: Double) -> [WakeSoundVerdict.Sample]?
}

/// Samples, about ten times a second, whether any program other than Heffy
/// is sending audio to an output device right now (Core Audio's process
/// objects, `kAudioProcessPropertyIsRunningOutput`, macOS 14). It reads no
/// audio and needs no permission. A program that keeps its output running
/// while quiet counts as playing: the request is then asked about first,
/// which is the safe side.
public final class OutputActivityMeter: WakeSoundSource {
    let queue = DispatchQueue(label: "heffy.wake.output")
    var timer: DispatchSourceTimer?
    var kept: [WakeSoundVerdict.Sample] = []
    let lock = NSLock()
    /// Reads one sample; replaceable in tests.
    var read: () -> Bool? = { OutputActivityMeter.othersPlaying() }
    var clock: () -> Double = { ProcessInfo.processInfo.systemUptime }

    public init() {}

    public func start() {
        guard timer == nil else { return }
        let t = DispatchSource.makeTimerSource(queue: queue)
        t.schedule(deadline: .now(), repeating: 0.1)
        t.setEventHandler { [weak self] in
            guard let self else { return }
            let sample = (at: self.clock(), playing: self.read())
            self.lock.lock()
            self.kept.append(sample)
            // Ten seconds is more than any look-back needs.
            if let last = self.kept.last { self.kept.removeAll { last.at - $0.at > 10 } }
            self.lock.unlock()
        }
        t.resume()
        timer = t
    }

    public func stop() {
        timer?.cancel()
        timer = nil
        lock.lock()
        kept.removeAll()
        lock.unlock()
    }

    public func samples(since: Double) -> [WakeSoundVerdict.Sample]? {
        guard timer != nil else { return nil }
        lock.lock()
        defer { lock.unlock() }
        return kept.filter { $0.at >= since }
    }

    /// True when another process runs audio output now, false when none
    /// does, nil when Core Audio could not say.
    public static func othersPlaying() -> Bool? {
        guard #available(macOS 14.2, *) else { return nil }  // no process objects: cannot tell
        let system = AudioObjectID(kAudioObjectSystemObject)
        var addr = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyProcessObjectList,
                                              mScope: kAudioObjectPropertyScopeGlobal,
                                              mElement: kAudioObjectPropertyElementMain)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(system, &addr, 0, nil, &size) == noErr else { return nil }
        let count = Int(size) / MemoryLayout<AudioObjectID>.size
        guard count > 0 else { return false }
        var ids = [AudioObjectID](repeating: 0, count: count)
        guard AudioObjectGetPropertyData(system, &addr, 0, nil, &size, &ids) == noErr else { return nil }
        let me = getpid()
        for id in ids.prefix(Int(size) / MemoryLayout<AudioObjectID>.size) {
            guard let pid = value(id, kAudioProcessPropertyPID, as: pid_t.self) else { return nil }
            if pid == me { continue }
            guard let running = value(id, kAudioProcessPropertyIsRunningOutput, as: UInt32.self) else { return nil }
            if running != 0 { return true }
        }
        return false
    }

    static func value<T>(_ id: AudioObjectID, _ selector: AudioObjectPropertySelector, as: T.Type) -> T? {
        var addr = AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal,
                                              mElement: kAudioObjectPropertyElementMain)
        var size = UInt32(MemoryLayout<T>.size)
        let p = UnsafeMutableRawPointer.allocate(byteCount: MemoryLayout<T>.size, alignment: MemoryLayout<T>.alignment)
        defer { p.deallocate() }
        guard AudioObjectGetPropertyData(id, &addr, 0, nil, &size, p) == noErr, Int(size) == MemoryLayout<T>.size else {
            return nil
        }
        return p.load(as: T.self)
    }
}
