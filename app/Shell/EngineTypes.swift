import Tonewood

/// Where the transport was at a moment, to work out where it is at another.
public struct Transport: Equatable {
    public var playing = false
    /// Told to play, but the song's recordings are still being read: it stands
    /// still until they are ready.
    public var waiting = false
    public var frame: UInt64 = 0
    /// When `frame` was, on `Engine.hostTime`'s clock.
    public var hostTime: UInt64 = 0
    public var sampleRate: Double = 48_000

    public init(playing: Bool = false, frame: UInt64 = 0, hostTime: UInt64 = 0, sampleRate: Double = 48_000) {
        self.playing = playing
        self.frame = frame
        self.hostTime = hostTime
        self.sampleRate = sampleRate
    }

    /// Follows the clock while playing, for at most half a second past the
    /// last block, so that a device that stops does not leave the playhead
    /// running.
    public func frame(at time: UInt64) -> Double {
        guard playing, !waiting else { return Double(frame) }
        let since = time >= hostTime ? Double(time - hostTime) : -Double(hostTime - time)
        return max(0, Double(frame) + min(since / 1e9, 0.5) * sampleRate)
    }
}

/// Why the audio device stopped by itself.
public enum Fault: Equatable {
    case unplugged, slept, changed, stopped
}

/// What became of the recordings of the song given to the engine.
public struct SongReport: Equatable {
    /// OK if it plays, apart from `silent` recordings, `missing` of which are
    /// not in the song's folder.
    public var code: Int32
    public var silent: Int
    public var missing: Int
    /// Sample libraries that can't be played.
    public var libraries = 0
    public var text: String
}

/// What became of a take's file. What reached the disk is always kept.
public struct TakeReport: Equatable {
    /// The transport frame it starts at.
    public var start: UInt64?
    /// Why it could not be written to its end.
    public var problem: String?
}

/// The part of a file in which something was played.
public struct Played: Equatable {
    /// Frames of the file before it.
    public var first: UInt64 = 0
    public var frames: UInt64 = 0
    /// The transport frame it was played at; nil while the song stood still.
    public var position: UInt64?
}

/// The part of the engine's status the app uses.
public struct EngineStatus: Equatable {
    public enum State: Equatable {
        case closed, opening, open, closing, faulted(Fault), failed
    }

    public var state = State.closed
    public var transport = Transport()
    /// Every output that is not headphones is silent.
    public var speakersMuted = false
    public var simulated = false
    /// A channel was relabelled, which only counts once the device is reopened.
    public var needsReopen = false
    public var overloads: UInt32 = 0
    /// Beats left before a take starts, or 0.
    public var countIn = 0
    /// How many frames late a take is against what its player heard.
    public var latency: UInt32 = 0
    /// Frames missing from takes because the disk could not keep up.
    public var lostFrames: UInt64 = 0
    /// Changes when the lists of devices or labels do.
    public var listGeneration: UInt64 = 0
    /// Peak of each input since the last status, 1 being full scale.
    public var inputPeaks: [Float] = []

    public init() {}

    init(_ raw: TonewoodStatus) {
        state = State(raw)
        transport = Transport(
            playing: raw.playing != 0,
            frame: raw.transport_frame,
            hostTime: raw.transport_host_ns,
            sampleRate: raw.sample_rate_hz == 0 ? 48_000 : Double(raw.sample_rate_hz))
        transport.waiting = raw.waiting != 0
        speakersMuted = raw.fully_muted != 0
        simulated = raw.simulated != 0
        needsReopen = raw.aliases_pending != 0
        overloads = raw.overloads
        countIn = Int(raw.count_in)
        latency = raw.latency_frames
        lostFrames = raw.capture_dropped_frames
        listGeneration = raw.snapshot_generation
        inputPeaks = withUnsafeBytes(of: raw.input_peak) {
            Array($0.bindMemory(to: Float.self).prefix(Int(raw.input_channels)))
        }
    }
}

extension EngineStatus.State {
    init(_ raw: TonewoodStatus) {
        switch Int32(raw.state) {
        case TONEWOOD_STATE_CLOSED: self = .closed
        case TONEWOOD_STATE_OPENING: self = .opening
        case TONEWOOD_STATE_OPEN: self = .open
        case TONEWOOD_STATE_CLOSING: self = .closing
        case TONEWOOD_STATE_FAULTED: self = .faulted(Fault(raw.fault))
        default: self = .failed
        }
    }
}

extension Fault {
    init(_ raw: UInt32) {
        switch Int32(raw) {
        case TONEWOOD_FAULT_DEVICE_REMOVED: self = .unplugged
        case TONEWOOD_FAULT_SLEPT: self = .slept
        case TONEWOOD_FAULT_SAMPLE_RATE_CHANGED, TONEWOOD_FAULT_BUFFER_SIZE_CHANGED,
            TONEWOOD_FAULT_STREAM_CONFIG_CHANGED, TONEWOOD_FAULT_FORMAT_CHANGED:
            self = .changed
        default: self = .stopped
        }
    }
}

public struct AudioDevice: Equatable, Identifiable {
    public var uid: String
    public var name: String
    public var inputs: Int
    public var outputs: Int
    public var isSimulated: Bool
    var rates: UInt32
    var rate: UInt32
    var buffers: ClosedRange<UInt32>

    public var id: String { uid }

    init(_ raw: TonewoodDevice) {
        uid = string(raw.uid)
        name = string(raw.name)
        inputs = Int(raw.input_channels)
        outputs = Int(raw.output_channels)
        isSimulated = raw.simulated != 0
        rates = raw.sample_rates
        rate = raw.sample_rate_hz
        buffers = raw.min_buffer_frames...max(raw.min_buffer_frames, raw.max_buffer_frames)
    }

    /// Without inputs there is still something to hear.
    public var isUsable: Bool { outputs > 0 && rates != 0 }

    /// Best first.
    private var supportedRates: [UInt32] {
        let known: [(UInt32, Int32)] = [
            (48_000, TONEWOOD_RATE_48000), (44_100, TONEWOOD_RATE_44100),
            (96_000, TONEWOOD_RATE_96000), (88_200, TONEWOOD_RATE_88200),
        ]
        return known.filter { rates & UInt32($0.1) != 0 }.map(\.0)
    }

    func supports(rate: UInt32) -> Bool { supportedRates.contains(rate) }

    /// The rate it runs at now if the engine can use it, else 48 kHz or the
    /// closest there is.
    var preferredRate: UInt32 {
        let supported = supportedRates
        return supported.contains(rate) ? rate : supported.first ?? 48_000
    }

    /// Whether it is a mic that a pair can be made with.
    var isMic: Bool { inputs > 0 && outputs == 0 }

    /// This output with `mic` for its inputs, as one device to the engine. Nil
    /// if they have no sample rate in common.
    func joined(with mic: AudioDevice) -> AudioDevice? {
        var pair = self
        pair.uid = Self.pairUID(output: uid, mic: mic.uid)
        pair.name = "\(name) with \(mic.name)"
        pair.inputs = mic.inputs
        pair.rates = rates & mic.rates
        let least = max(buffers.lowerBound, mic.buffers.lowerBound)
        pair.buffers = least...max(least, min(buffers.upperBound, mic.buffers.upperBound))
        guard inputs == 0, isUsable, mic.isMic, pair.rates != 0, pair.uid.utf8.count <= Int(TONEWOOD_UID_MAX)
        else { return nil }
        return pair
    }

    static func pairUID(output: String, mic: String) -> String { "\(TONEWOOD_PAIR_PREFIX)\(output)\n\(mic)" }

    /// Without the mic, if `uid` stands for two joined.
    static func outputUID(of uid: String) -> String {
        guard uid.hasPrefix(TONEWOOD_PAIR_PREFIX) else { return uid }
        return uid.dropFirst(TONEWOOD_PAIR_PREFIX.count).split(separator: "\n", maxSplits: 1).first.map(String.init) ?? uid
    }

    private static let macSpeakers = "BuiltInSpeakerDevice"
    private static let macHeadphoneJack = "BuiltInHeadphoneOutputDevice"

    /// What the Mac has of its own, in case nothing else is connected. Whatever
    /// is in its headphone jack comes first, as it does for macOS.
    public static func mac(in devices: [AudioDevice]) -> AudioDevice? {
        [macHeadphoneJack, macSpeakers].lazy.compactMap { uid in
            devices.first { $0.uid == uid && $0.isUsable }
        }.first
    }

    /// The chosen device; without its mic its output alone; or else a stand-in.
    static func best(
        _ chosen: String?, in devices: [AudioDevice], standIn: ([AudioDevice]) -> AudioDevice?
    ) -> AudioDevice? {
        if let found = find(chosen, in: devices) { return found.device }
        if let chosen, let output = find(outputUID(of: chosen), in: devices) { return output.device }
        return standIn(devices)
    }

    /// Labels for what needs no asking and has none among `labels`: outputs
    /// already labelled with another mic or none, the Mac's own speakers, and
    /// mics. Nothing is taken for headphones, which stay on beside a live mic.
    func knownLabels(besides labels: [ChannelLabel]) -> [ChannelLabel] {
        let output = Self.outputUID(of: uid)
        var known: [ChannelLabel] = []
        for channel in 0..<outputs {
            let same = labels.filter {
                !$0.isInput && $0.channel == channel && Self.outputUID(of: $0.deviceUID) == output
            }
            if same.contains(where: { $0.deviceUID == uid }) { continue }
            // Where they disagree, the one that is silent beside a mic.
            if let label = same.first(where: { $0.use != .output(.headphones) }) ?? same.first {
                known.append(ChannelLabel(deviceUID: uid, channel: channel, name: label.name, use: label.use))
            } else if output == Self.macSpeakers {
                known.append(
                    ChannelLabel(deviceUID: uid, channel: channel, name: "Output \(channel + 1)", use: .output(.speakers)))
            }
        }
        // Inputs of a pair come from a device that is nothing but a mic.
        for channel in 0..<(uid == output ? 0 : inputs)
        where !labels.contains(where: { $0.isInput && $0.channel == channel && $0.deviceUID == uid }) {
            known.append(ChannelLabel(deviceUID: uid, channel: channel, name: "Input \(channel + 1)", use: .input(.mic)))
        }
        return known
    }

    /// The device, or the two joined, that `uid` stands for.
    static func find(_ uid: String?, in devices: [AudioDevice]) -> (device: AudioDevice, output: AudioDevice, mic: AudioDevice?)? {
        guard let uid else { return nil }
        if let device = devices.first(where: { $0.uid == uid }) { return (device, device, nil) }
        guard uid.hasPrefix(TONEWOOD_PAIR_PREFIX) else { return nil }
        let uids = uid.dropFirst(TONEWOOD_PAIR_PREFIX.count).split(separator: "\n", maxSplits: 1).map(String.init)
        guard uids.count == 2, let output = devices.first(where: { $0.uid == uids[0] }),
            let mic = devices.first(where: { $0.uid == uids[1] }), let pair = output.joined(with: mic)
        else { return nil }
        return (pair, output, mic)
    }

    var preferredBuffer: UInt32 { min(max(128, buffers.lowerBound), buffers.upperBound) }
}

/// What is plugged into an input. Anything not known is treated like a mic.
public enum InputKind: UInt32, CaseIterable {
    case mic, instrument, line, digital, unknown

    public var title: String {
        switch self {
        case .mic: "Microphone"
        case .instrument: "Guitar or bass"
        case .line: "Keyboard or other line"
        case .digital: "Digital"
        case .unknown: "Not set"
        }
    }
}

/// What an output feeds. Only headphones stay on while a mic is live.
public enum OutputRole: UInt32, CaseIterable {
    case speakers, headphones, other, unknown

    public var title: String {
        switch self {
        case .speakers: "Speakers"
        case .headphones: "Headphones"
        case .other: "Something else"
        case .unknown: "Not set"
        }
    }
}

public enum ChannelUse: Equatable {
    case input(InputKind)
    case output(OutputRole)
}

/// The user's name for one channel (counted from 0) of a device, and its use.
public struct ChannelLabel: Equatable {
    public var deviceUID: String
    public var channel: Int
    public var name: String
    public var use: ChannelUse

    public init(deviceUID: String, channel: Int, name: String, use: ChannelUse) {
        self.deviceUID = deviceUID
        self.channel = channel
        self.name = name
        self.use = use
    }

    init?(_ raw: TonewoodAlias) {
        deviceUID = string(raw.device_uid)
        channel = Int(raw.channel)
        name = string(raw.name)
        if raw.direction == UInt32(TONEWOOD_ALIAS_INPUT) {
            use = .input(InputKind(rawValue: raw.kind_or_role) ?? .unknown)
        } else {
            use = .output(OutputRole(rawValue: raw.kind_or_role) ?? .unknown)
        }
    }

    var isInput: Bool {
        if case .input = use { true } else { false }
    }
}
