import AppKit
import CoreAudio
import Foundation

/*
 * Find my Mac: a looping sound that is heard on a muted Mac and while headphones are in use. It plays through the
 * built-in speakers with their volume up, puts their volume back afterwards, and ends by itself after a minute.
 *
 * The old volume is written down before it is raised. If Bridgey is killed while ringing, the next launch puts it
 * back, unless someone has changed the volume since.
 */

struct FindMacVolume: Codable, Equatable {
    var level: Float
    var muted: Bool

    static let ringing = FindMacVolume(level: 1, muted: false)

    /// Core Audio rounds a level to the device's own steps.
    func isAbout(_ other: FindMacVolume) -> Bool { muted == other.muted && abs(level - other.level) < 0.02 }
}

/// The Mac's side of the alarm; tests replace it.
struct FindMacOutput {
    /// The built-in speakers' device UID. Nil when this Mac has none, or its only output is feeding headphones now:
    /// the volume is never raised on someone's ears.
    var speakers: () -> String?
    var volume: (_ speakers: String) -> FindMacVolume?
    var setVolume: (_ speakers: String, _ volume: FindMacVolume) -> Void
    /// Starts the looping sound, on the speakers when given; returns what stops it, or nil when nothing plays.
    var play: (_ speakers: String?) -> (() -> Void)?
    /// Runs the work after a delay; returns what cancels it.
    var schedule: (_ delay: TimeInterval, _ work: @escaping () -> Void) -> () -> Void

    static var live: FindMacOutput {
        FindMacOutput(
            // A test instance leaves the Mac's volume alone.
            speakers: { TestInstance.enabled ? nil : BuiltInSpeakers.find()?.uid },
            volume: { uid in
                guard let device = BuiltInSpeakers.find(), device.uid == uid, let level = CoreAudioOutput.volume(device.id) else { return nil }
                return FindMacVolume(level: level, muted: CoreAudioOutput.muted(device.id) ?? false)
            },
            setVolume: { uid, volume in
                guard let device = BuiltInSpeakers.find(), device.uid == uid else { return }
                _ = CoreAudioOutput.setVolume(device.id, volume.level)
                _ = CoreAudioOutput.setMuted(device.id, volume.muted)
            },
            play: { uid in
                guard let sound = NSSound(contentsOfFile: "/System/Library/Sounds/Funk.aiff", byReference: true) else { return nil }
                sound.loops = true
                if let uid { sound.playbackDeviceIdentifier = uid }
                if !sound.play() {
                    // The speakers refused: the usual output is better than silence.
                    guard uid != nil else { return nil }
                    sound.playbackDeviceIdentifier = nil
                    guard sound.play() else { return nil }
                }
                return { sound.stop() }
            },
            schedule: { delay, work in
                let item = DispatchWorkItem(block: work)
                DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: item)
                return { item.cancel() }
            }
        )
    }
}

@MainActor
final class FindMacAlarm {
    static let limit: TimeInterval = 60
    /// Below the screen sharing pill, which sits at the top of the same screen.
    static let pillInset: CGFloat = 66
    static let savedKey = "findMac.restoreVolume"

    private struct Saved: Codable {
        let speakers: String
        let volume: FindMacVolume
    }

    private let output: FindMacOutput
    private let defaults: UserDefaults
    private var stopSound: (() -> Void)?
    private var cancelLimit: (() -> Void)?

    init(output: FindMacOutput = .live, defaults: UserDefaults = .standard) {
        self.output = output
        self.defaults = defaults
        restoreAfterCrash()
    }

    /// False when nothing plays. `onTimeout` runs after a minute; it is the caller's turn to call `stop`.
    func start(onTimeout: @escaping () -> Void) -> Bool {
        guard stopSound == nil else { return true }
        let speakers = output.speakers()
        if let speakers, let before = output.volume(speakers), !before.isAbout(.ringing) {
            // Written before the volume goes up, so it is there whatever happens next.
            defaults.set(try? JSONEncoder().encode(Saved(speakers: speakers, volume: before)), forKey: Self.savedKey)
            output.setVolume(speakers, .ringing)
        }
        guard let stopSound = output.play(speakers) else {
            restoreVolume()
            return false
        }
        self.stopSound = stopSound
        cancelLimit = output.schedule(Self.limit, onTimeout)
        return true
    }

    func stop() {
        guard let stopSound else { return }
        cancelLimit?()
        cancelLimit = nil
        stopSound()
        self.stopSound = nil
        restoreVolume()
    }

    private func takeSaved() -> Saved? {
        guard let data = defaults.data(forKey: Self.savedKey) else { return nil }
        defaults.removeObject(forKey: Self.savedKey)
        return try? JSONDecoder().decode(Saved.self, from: data)
    }

    private func restoreVolume() {
        if let saved = takeSaved() { output.setVolume(saved.speakers, saved.volume) }
    }

    /// Bridgey ended while ringing: the volume goes back if it is still where the alarm left it.
    private func restoreAfterCrash() {
        guard let saved = takeSaved(), output.volume(saved.speakers)?.isAbout(.ringing) == true else { return }
        output.setVolume(saved.speakers, saved.volume)
    }
}

/// The Mac's own speakers, whatever the current output is.
enum BuiltInSpeakers {
    /// 'ispk', the internal speaker (IOAudioTypes.h). On Macs whose headphone socket shares the device this reads
    /// 'hdpn' while headphones are in.
    private static let internalSpeaker: UInt32 = 0x6973_706B

    static func find() -> (id: AudioDeviceID, uid: String)? {
        for device in devices() where number(device, kAudioDevicePropertyTransportType, kAudioObjectPropertyScopeGlobal) == kAudioDeviceTransportTypeBuiltIn
            && number(device, kAudioDevicePropertyDataSource, kAudioDevicePropertyScopeOutput) == internalSpeaker {
            if let name = deviceUID(device) { return (device, name) }
        }
        return nil
    }

    private static func devices() -> [AudioDeviceID] {
        var address = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDevices, mScope: kAudioObjectPropertyScopeGlobal,
                                                 mElement: kAudioObjectPropertyElementMain)
        let system = AudioObjectID(kAudioObjectSystemObject)
        var size = UInt32(0)
        guard AudioObjectGetPropertyDataSize(system, &address, 0, nil, &size) == noErr, size > 0 else { return [] }
        var devices = [AudioDeviceID](repeating: 0, count: Int(size) / MemoryLayout<AudioDeviceID>.size)
        guard AudioObjectGetPropertyData(system, &address, 0, nil, &size, &devices) == noErr else { return [] }
        return Array(devices.prefix(Int(size) / MemoryLayout<AudioDeviceID>.size))
    }

    private static func number(_ device: AudioDeviceID, _ selector: AudioObjectPropertySelector, _ scope: AudioObjectPropertyScope) -> UInt32? {
        var address = AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
        guard AudioObjectHasProperty(device, &address) else { return nil }
        var value = UInt32(0)
        var size = UInt32(MemoryLayout<UInt32>.size)
        guard AudioObjectGetPropertyData(device, &address, 0, nil, &size, &value) == noErr else { return nil }
        return value
    }

    private static func deviceUID(_ device: AudioDeviceID) -> String? {
        var address = AudioObjectPropertyAddress(mSelector: kAudioDevicePropertyDeviceUID, mScope: kAudioObjectPropertyScopeGlobal,
                                                 mElement: kAudioObjectPropertyElementMain)
        var value: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        guard AudioObjectGetPropertyData(device, &address, 0, nil, &size, &value) == noErr else { return nil }
        return value?.takeRetainedValue() as String?
    }
}
