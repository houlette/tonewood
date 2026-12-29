import Foundation
import Observation

/// Everything the windows show, and everything they can ask for.
@MainActor
@Observable
public final class AppModel {
    /// Something wrong that stays on screen until it is dealt with.
    public struct Notice: Equatable {
        public enum Fix: Equatable { case reopen, setUp }

        public var title: String
        public var detail: String
        public var fix: Fix?
    }

    public enum Key { case space, escape, enter, up, down }

    // What is on screen.
    public var lens = Lens.write
    public var selectedPart = BandPart.vocals
    public var toneFolded = false
    public var palette: Palette?
    public var settingUp = false
    /// The last thing that went wrong, for a few seconds.
    public private(set) var message: String?

    // What the engine says.
    public private(set) var state = EngineStatus.State.closed
    public private(set) var playing = false
    public private(set) var position = SongPosition(beats: 0)
    /// The first bar, from 0, of the timeline's page.
    public private(set) var firstBar = 0
    public private(set) var level = InputLevel()
    public private(set) var speakersMuted = false
    public private(set) var simulated = false
    /// The device is being opened, or closed to open it again.
    public private(set) var reopening = false
    public private(set) var devices: [AudioDevice] = []
    public private(set) var labels: [ChannelLabel] = []

    // What the user set.
    public private(set) var deviceUID: String?
    /// 0 is all band, 1 all me.
    public private(set) var balance = 0.5
    public private(set) var reverb = false
    /// Inputs heard in the headphones, counted from 0.
    public private(set) var heard: Set<Int> = []

    public let meter = Meter()

    @ObservationIgnored private let engine: Engine?
    @ObservationIgnored private let settings: UserDefaults
    @ObservationIgnored private let labelFile: URL
    /// Read every frame by the timeline, so not observed.
    @ObservationIgnored public private(set) var transport = Transport()
    @ObservationIgnored private var listGeneration: UInt64?
    @ObservationIgnored private var lastTick: UInt64?
    @ObservationIgnored private var messageLeft = 0.0
    @ObservationIgnored private var labelsLoaded = false
    @ObservationIgnored private var triedSavedDevice = false

    /// The reverb's level when it is on.
    private static let reverbLevel: Float = 0.35
    private static let deviceKey = "audioDevice"

    /// `labelFile` is shared with `daw-cli`.
    public init(engine: Engine?, settings: UserDefaults, labelFile: URL) {
        self.engine = engine
        self.settings = settings
        self.labelFile = labelFile
        deviceUID = settings.string(forKey: Self.deviceKey)
        engine?.loadLabels(from: labelFile) { [weak self] outcome in
            // Without its labels the engine takes every channel for unknown,
            // which is safe, but the file must not be written over.
            MainActor.assumeIsolated {
                self?.labelsLoaded = outcome.isOK
                if !outcome.isOK { self?.say("Your names for inputs and outputs could not be read. \(outcome.text)") }
            }
        }
    }

    public static var defaultLabelFile: URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/Tonewood/io-aliases.txt")
    }

    // MARK: Each frame

    /// Takes in what the engine published. Call it about 30 times a second.
    public func tick(now: UInt64 = Engine.hostTime) {
        let seconds = lastTick.map { now > $0 ? Double(now - $0) / 1e9 : 0 } ?? 0
        lastTick = now
        if message != nil {
            messageLeft -= seconds
            if messageLeft <= 0 { message = nil }
        }
        guard let engine else { return set(\.state, .failed) }
        let listsChanged = engine.poll()
        guard let status = engine.status() else { return }
        if listsChanged || status.listGeneration != listGeneration {
            listGeneration = status.listGeneration
            set(\.devices, engine.devices())
            set(\.labels, engine.labels())
        }
        openSavedDevice()

        transport = status.transport
        set(\.state, status.state)
        set(\.playing, status.state == .open && status.transport.playing)
        set(\.speakersMuted, status.speakersMuted)
        set(\.simulated, status.simulated)
        let beats = self.beats(at: now)
        set(\.position, SongPosition(beats: beats))
        set(\.firstBar, Timeline.firstBar(atBeats: beats))
        var level = self.level
        level.update(peak: status.inputPeaks.max() ?? 0, seconds: seconds)
        set(\.level, level)
        // Relabelled channels count from the next open.
        if status.needsReopen, status.state == .open { reopen() }
    }

    /// Observers are told of every assignment, so only make real ones.
    private func set<Value: Equatable>(_ path: ReferenceWritableKeyPath<AppModel, Value>, _ value: Value) {
        if self[keyPath: path] != value { self[keyPath: path] = value }
    }

    /// Beats from the start of the song at a time on `Engine.hostTime`'s clock.
    public func beats(at time: UInt64) -> Double {
        meter.beats(atFrame: transport.frame(at: time), sampleRate: transport.sampleRate)
    }

    // MARK: The audio device

    /// Whether there is a device to play through right now.
    public var isReady: Bool { state == .open && !reopening }

    public var device: AudioDevice? { devices.first { $0.uid == deviceUID } }

    public var notice: Notice? {
        switch state {
        case .failed:
            Notice(title: "The audio engine stopped.", detail: "Quit Tonewood and open it again.")
        case .faulted(.unplugged):
            Notice(title: "The interface is unplugged.", detail: "Plug it in, then connect again.", fix: .reopen)
        case .faulted(.slept):
            Notice(title: "Your Mac went to sleep.", detail: "Playback stopped.", fix: .reopen)
        case .faulted(.changed):
            Notice(title: "The interface's settings changed.", detail: "Playback stopped.", fix: .reopen)
        case .faulted(.stopped):
            Notice(title: "The interface stopped responding.", detail: "Playback stopped.", fix: .reopen)
        case .closed where !reopening && !settingUp:
            Notice(
                title: "Tonewood isn't connected to your audio interface.",
                detail: "Nothing can be played or heard until it is.", fix: .setUp)
        default:
            nil
        }
    }

    public func fix(_ fix: Notice.Fix) {
        switch fix {
        case .reopen: reopen()
        case .setUp: setUp()
        }
    }

    public func setUp() {
        palette = nil
        settingUp = true
        engine?.refreshDevices()
    }

    /// Uses `device` from now on.
    public func use(_ device: AudioDevice) {
        guard device.isUsable, !reopening else { return }
        deviceUID = device.uid
        settings.set(device.uid, forKey: Self.deviceKey)
        reopen()
    }

    /// The interface used last time, once the engine has listed it. A label
    /// file that is still loading would only make it open twice.
    private func openSavedDevice() {
        guard !triedSavedDevice, let device, state == .closed else { return }
        triedSavedDevice = true
        open(device)
    }

    private func reopen() {
        guard let engine, !reopening else { return }
        triedSavedDevice = true
        reopening = true
        engine.close { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                if let device = self.device {
                    self.open(device)
                } else {
                    self.reopening = false
                    self.say("The interface isn't there. Check its cable and power.")
                    engine.refreshDevices()
                }
            }
        }
    }

    private func open(_ device: AudioDevice) {
        reopening = true
        heard = []
        engine?.open(device) { [weak self] outcome in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.reopening = false
                guard outcome.isOK else {
                    return self.say("\(device.name) could not be opened. \(outcome.text)")
                }
                self.engine?.setTempo(self.meter.bpm)
                self.sendHeadphones()
            }
        }
    }

    // MARK: Labels

    /// How many outputs of the device in use feed headphones.
    public var hasHeadphones: Bool {
        labels.contains { $0.deviceUID == deviceUID && $0.use == .output(.headphones) }
    }

    /// An output nobody has labelled may be a speaker, so it isn't called off.
    public var speakerState: String {
        if speakersMuted { return "Speakers off" }
        let known = labels.contains { $0.deviceUID == deviceUID && $0.use == .output(.speakers) }
        return known ? "Speakers on" : "Speakers not set"
    }

    public func inputKind(_ channel: Int) -> InputKind {
        if case .input(let kind) = label(channel, input: true)?.use { kind } else { .unknown }
    }

    public func outputRole(_ channel: Int) -> OutputRole {
        if case .output(let role) = label(channel, input: false)?.use { role } else { .unknown }
    }

    public func channelName(_ channel: Int, input: Bool) -> String {
        label(channel, input: input)?.name ?? "\(input ? "Input" : "Output") \(channel + 1)"
    }

    private func label(_ channel: Int, input: Bool) -> ChannelLabel? {
        labels.first { $0.deviceUID == deviceUID && $0.channel == channel && $0.isInput == input }
    }

    public func setUse(_ use: ChannelUse, channel: Int) {
        guard let engine, let deviceUID else { return }
        guard labelsLoaded else {
            return say("Not changed: your saved names for inputs and outputs could not be read.")
        }
        var label = ChannelLabel(deviceUID: deviceUID, channel: channel, name: "", use: use)
        label.name = channelName(channel, input: label.isInput)
        engine.setLabel(label) { [weak self] outcome in
            MainActor.assumeIsolated { self?.report(outcome, "That could not be changed.") }
        }
        let folder = labelFile.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        engine.saveLabels(to: labelFile) { [weak self] outcome in
            MainActor.assumeIsolated { self?.report(outcome, "Your inputs and outputs could not be saved.") }
        }
    }

    // MARK: Headphones

    public func setBalance(_ value: Double) {
        balance = min(max(value, 0), 1)
        engine?.setTilt(Float(1 - 2 * balance))
    }

    public func setReverb(_ on: Bool) {
        reverb = on
        engine?.setReverb(on ? Self.reverbLevel : 0)
    }

    private func sendHeadphones() {
        setBalance(balance)
        setReverb(reverb)
    }

    /// Lets the player hear an input in the headphones, and nowhere else if it
    /// is a mic.
    public func setHeard(_ on: Bool, input: Int) {
        engine?.setHeard(on, input: input) { [weak self] outcome in
            MainActor.assumeIsolated {
                guard let self else { return }
                guard outcome.isOK else { return self.report(outcome, "That could not be changed.") }
                if on { self.heard.insert(input) } else { self.heard.remove(input) }
            }
        }
    }

    // MARK: Transport

    public func playOrStop() {
        guard !reopening else { return say("Still connecting to the interface. Try again in a moment.") }
        guard isReady else {
            return say("Nothing to play through yet. Set up your inputs and outputs first.")
        }
        if playing {
            engine?.stop()
        } else {
            engine?.play { [weak self] outcome in
                MainActor.assumeIsolated { self?.report(outcome, "Playback did not start.") }
            }
        }
    }

    public func goToStart() {
        engine?.locate(0) { [weak self] outcome in
            MainActor.assumeIsolated { self?.report(outcome, "The playhead did not move.") }
        }
    }

    // MARK: Keys and commands

    public func go(to lens: Lens) {
        palette = nil
        self.lens = lens
    }

    public func togglePalette() {
        guard !settingUp else { return }
        palette = palette == nil ? Palette() : nil
    }

    /// Handles a key wherever the focus is, and returns whether it did.
    /// `typing` says that the focus is in a text field.
    public func press(_ key: Key, typing: Bool, repeated: Bool = false) -> Bool {
        if palette != nil {
            switch key {
            case .escape: palette = nil
            case .enter: if let chosen = palette?.chosen { run(chosen) }
            case .up: palette?.move(-1)
            case .down: palette?.move(1)
            case .space: return false
            }
            return true
        }
        // Space always plays or stops, except while typing.
        guard key == .space, !typing, !settingUp else { return false }
        if !repeated { playOrStop() }
        return true
    }

    public func run(_ command: Command) {
        palette = nil
        switch command.action {
        case .go(let lens): go(to: lens)
        case .playOrStop: playOrStop()
        case .toStart: goToStart()
        case .reverb: setReverb(!reverb)
        case .setUp: setUp()
        case .foldTone:
            lens = .sculpt
            toneFolded.toggle()
        case .edit(let part):
            selectedPart = part
            lens = .sculpt
        }
    }

    private func report(_ outcome: Engine.Outcome, _ problem: String) {
        if !outcome.isOK { say("\(problem) \(outcome.text)") }
    }

    private func say(_ text: String) {
        message = text.trimmingCharacters(in: .whitespaces)
        messageLeft = 6
    }
}
