import Foundation
import Observation
import Tonewood

/// Everything the windows show, and everything they can ask for.
@MainActor
@Observable
public final class AppModel {
    /// Something wrong that stays on screen until it is dealt with.
    public struct Notice: Equatable {
        public enum Fix: Equatable { case reopen, setUp, saveAgain, dismiss }

        public var title: String
        public var detail: String
        public var fix: Fix?
    }

    /// Questions only a file dialog can answer.
    public enum FileQuestion { case newSong, openSong }

    public enum Key { case space, escape, enter, up, down, record, retake }

    public enum Recording: Equatable {
        case off
        /// Beats left of the count-in; 0 while the speakers go quiet or the
        /// song is read.
        case countIn(Int)
        case on
        /// Going into the song.
        case finishing
    }

    /// Where the playhead is in a take that only counts for some bars.
    public enum Punch: Equatable { case before, inside, after }

    /// The take that is counted in, recorded or put into the song.
    private struct Take {
        var name: String
        /// For one of notes no file, but still its own.
        var path: String
        /// What is played on keyboards, and not an input.
        var notes = false
        var part: BandPart.ID
        /// The bar it starts at, from 1.
        var bar: Int
        var file: SongFile
        /// The engine's count of lost frames before it.
        var lostBefore: UInt64
        /// The only bars it counts for, if it is punched in.
        var stretch: ClosedRange<Int>?
        /// Over and over, until it is stopped.
        var repeats = false
        /// Those as transport frames, and the frame to stop at after them.
        var punch: (frames: Range<UInt64>, stop: UInt64)?
        /// The interface stopped before the user did.
        var interrupted = false
        /// The user ended it.
        var stopped = false
        /// The user wants to play it again, once it has ended.
        var again = false
    }

    /// The take that went into the open song last.
    private struct LastTake {
        var name: String
        var part: BandPart.ID
        var bar: Int
        var stretch: ClosedRange<Int>?
        var repeats = false
        /// Of the passes it was made in, the one that was put into the song.
        var heard: String
        /// As `Take.path`.
        var path: String
        /// The clips it is, if it is one of notes.
        var notes: [UInt64]?
    }

    // What is on screen.
    public var lens = Lens.write
    public var selectedPart = BandPart.ofNewSong[0].id {
        didSet {
            guard selectedPart != oldValue else { return }
            askedEditor = nil
            showTakes()
            readOutlines()
            playSelectedPart()
        }
    }
    public var toneFolded = false
    public var takesFolded = false
    /// The parts whose lanes show under them.
    public internal(set) var openParts: Set<BandPart.ID> = []
    /// The lane whose name is being typed.
    public var renamingLane: PartLane.ID?
    /// What to show below the timeline, whatever the part is. See `editor`.
    public var askedEditor: Editor?
    public var palette: Palette?
    public var settingUp = false
    public enum SetupPage: String, CaseIterable {
        case sound = "Sound"
        case keyboard = "Keyboard buttons and knobs"
    }
    /// What the panel for setting up shows.
    public var setupPage = SetupPage.sound
    public var showsSongSettings = false
    /// The last thing that went wrong, for a few seconds.
    public private(set) var message: String?

    // What the engine says.
    public private(set) var state = EngineStatus.State.closed
    public private(set) var playing = false
    public private(set) var position = SongPosition(bar: 1, beat: 1)
    /// The bar at the timeline's left edge, from 0 and in parts of a bar.
    public private(set) var viewStart = 0.0
    /// Whether the timeline turns to keep the playhead in view.
    public private(set) var following = true
    /// The beats in each bar that shows, if only in part.
    public private(set) var beatsInBars = AppModel.steadyBars
    /// The recordings in those bars.
    public private(set) var recordings: [RecordingBlock] = []
    /// What was played on a keyboard, as far as it shows.
    public private(set) var playedNotes: [NoteBlock] = []
    /// The takes of the selected part, over the same bars.
    public private(set) var takes: [TakeLane] = []
    /// Bars chosen on the ruler, from 1: only they are recorded, or replaced
    /// by another take.
    public private(set) var stretch: ClosedRange<Int>?
    /// How many bars to play along to before and after them.
    public private(set) var runUp = 2
    public private(set) var punching: Punch?
    /// Whether the chosen bars are recorded over and over until stopped.
    public private(set) var repeats = false
    /// Which time through them is being recorded, from 1, while they repeat.
    public private(set) var pass: Int?
    /// Goes up when more of their outlines has been read.
    public private(set) var outlinesRead = 0
    /// Of the inputs chosen for recording.
    public private(set) var level = InputLevel()
    /// Of each input of the device in use.
    public private(set) var inputLevels: [InputLevel] = []
    public private(set) var speakersMuted = false
    public private(set) var simulated = false
    /// The device is being opened, or closed to open it again.
    public private(set) var reopening = false
    public private(set) var devices: [AudioDevice] = []
    public private(set) var labels: [ChannelLabel] = []

    public private(set) var recording = Recording.off
    /// What the take being recorded is called, or else the next one.
    public var takeName: String { take?.name ?? (recordsNotes ? notesName(part) : nextTakeName(for: part)) }
    /// The parts that could take notes, but for which Record is to take sound.
    private var soundParts: Set<BandPart.ID> = []
    /// The part it is on, or will be.
    public var recordingPart: BandPart { parts.first { $0.id == take?.part } ?? part }
    /// The inputs a take records, counted from 0: one, or a pair for stereo.
    public private(set) var recordInputs = [0]
    /// What was played without recording is being put into the song.
    public private(set) var keeping = false

    // The open song.
    public private(set) var song: Song?
    /// In playing order.
    public private(set) var sections: [SongSection] = []
    /// The words and chords at the playhead; nil if the song has none.
    public private(set) var prompt: Prompt?
    /// The section whose words are being typed.
    public var editingWords: SongSection.ID?
    /// What the next thing added to the song will have as its id.
    @ObservationIgnored private(set) var nextID: UInt64?
    /// Up to the end of its last section or recording.
    public private(set) var songBars = 0
    public private(set) var saveState = SaveState.saved
    /// The change that undo would take back, and redo make again.
    public private(set) var undoLabel: String?
    public private(set) var redoLabel: String?
    /// Another song is being opened or this one saved, and the disk awaited.
    public private(set) var waitingForDisk = false
    /// Opened lately, the latest first.
    public private(set) var recentSongs: [URL] = []

    /// The Mac's own keyboard while it plays the selected part.
    public internal(set) var typedKeys: TypedKeys?

    /// What a MIDI keyboard's buttons and knobs do.
    public private(set) var controls = ControlMap()
    /// What the next button or knob to be moved is for.
    public private(set) var learning: ControlTarget?

    // What the user set.
    /// The device in use, which is another than the chosen one while that is away.
    public private(set) var deviceUID: String?
    /// The device the user chose, perhaps joined with a mic.
    private var chosenUID: String?
    private var awayDismissed = false
    /// 0 is all band, 1 all me.
    public private(set) var balance = 0.5
    public private(set) var reverb = false
    public private(set) var sectionCues = SectionCues.none
    /// Inputs heard in the headphones, counted from 0.
    public private(set) var heard: Set<Int> = []

    public let meter = Meter()

    /// Shows a file dialog, then calls `newSong(at:)` or `openSong(at:)`.
    @ObservationIgnored public var ask: ((FileQuestion) -> Void)?
    /// Whether macOS lets the app use inputs; without, they are silent.
    @ObservationIgnored public var mayRecord: () -> Bool = { true }
    /// What to play through while the chosen device is away, or none was chosen.
    @ObservationIgnored public var standIn: ([AudioDevice]) -> AudioDevice? = { _ in nil }
    @ObservationIgnored private var file: SongFile?
    private var take: Take?
    private var lastTake: LastTake?
    /// Waits for the take to be in the song.
    @ObservationIgnored private var afterTake: (() -> Void)?
    @ObservationIgnored private var latency: UInt32 = 0
    @ObservationIgnored private var lostFrames: UInt64 = 0
    /// Asked for while waiting for the disk.
    @ObservationIgnored private var nextSong: URL?
    /// Something the user should know about the song just opened.
    private var songNotice: Notice?
    /// Why recordings of the open song are not heard, and what was last told.
    /// What the engine was last told that the keyboards play.
    private var livePart: (id: BandPart.ID, orPiano: Bool)?
    private var unheard: Notice?
    @ObservationIgnored private var toldUnheard: Notice?
    /// Recordings that were missing when the song was opened.
    @ObservationIgnored private var missingRecordings = 0
    /// What the engine repeats. Its frames count on past the end of it.
    @ObservationIgnored private var repeated: Range<UInt64>?
    @ObservationIgnored private(set) var layout = SongFile.Layout(sections: [], clips: [])
    @ObservationIgnored private var page: TimelinePage?
    /// A recording being dragged on the timeline.
    var shaping: Shaping?
    /// Bars gone by at the playhead.
    @ObservationIgnored private(set) var playhead = 0.0
    /// The bar the playhead was sent to, from 0, until it is there, and how
    /// long to wait for it.
    @ObservationIgnored private var heading: (bar: Int, seconds: Double)?
    /// By recording, for as long as the song is open.
    @ObservationIgnored private var waveforms: [UInt64: Waveform] = [:]
    @ObservationIgnored private var readingOutlines = false
    /// How many songs were opened: what is read may be of the one before.
    @ObservationIgnored private(set) var songsOpened = 0
    /// Everything that waits for the disk, one thing at a time.
    @ObservationIgnored private let disk = DispatchQueue(label: "tonewood.songs", qos: .userInitiated)

    /// How long until it is given up on.
    @ObservationIgnored private var learningLeft = 0.0
    @ObservationIgnored private var pickups: [ControlID: Pickup] = [:]
    /// Has a voice say something, without playing it: answers with the samples
    /// and their rate, or with none.
    @ObservationIgnored public var speak: ((String, @escaping @MainActor ([Float], Double) -> Void) -> Void)?
    /// What the voice was asked to say already.
    @ObservationIgnored private var spoken: Set<String> = []
    @ObservationIgnored let engine: Engine?
    @ObservationIgnored private let settings: UserDefaults
    @ObservationIgnored private let labelFile: URL
    /// Read every frame by the timeline, so not observed.
    @ObservationIgnored public private(set) var transport = Transport()
    @ObservationIgnored private var listGeneration: UInt64?
    @ObservationIgnored private var lastTick: UInt64?
    @ObservationIgnored private var messageLeft = 0.0
    /// How long playing has waited for the disk.
    @ObservationIgnored private var waited = 0.0
    /// The rate the interface was opened at, once it is open.
    @ObservationIgnored private var openRate: UInt32?
    @ObservationIgnored private var labelsLoaded = false
    /// They were read, or can't be.
    @ObservationIgnored private var labelsAnswered = false
    /// Labels the engine was sent and hasn't answered for, the latest last.
    @ObservationIgnored private var sentLabels: [ChannelLabel] = []
    /// A device came or went, and the engine hasn't been asked for the list yet.
    @ObservationIgnored private var devicesDue = false
    @ObservationIgnored private var triedSavedDevice = false
    /// A level's slider is being dragged.
    @ObservationIgnored private var holdingLevel = false
    /// How long until a level left alone counts as set. Keys do not say when
    /// they are done with it.
    @ObservationIgnored private var levelRests: Double?
    private static let levelRest = 1.0

    /// The reverb's level when it is on.
    private static let reverbLevel: Float = 0.35
    private static let deviceKey = "audioDevice"
    private static let deviceNameKey = "audioDeviceName"
    private static let micsKey = "micOfEachOutput"
    private static let controlsKey = "keyboardControls"
    private static let songKey = "openSong"
    private static let sectionCuesKey = "sectionCues"
    /// The count goes this far; past it there are chimes.
    private static let mostCounted = 12
    private static let runUpKey = "runUpBars"
    private static let recordInputsKey = "recordInputs"
    private static let recentKey = "recentSongs"
    private static let steadyBars = [Int](repeating: Meter.beatsPerBar, count: Timeline.barsShown)

    /// `labelFile` is shared with `daw-cli`.
    public init(engine: Engine?, settings: UserDefaults, labelFile: URL) {
        self.engine = engine
        self.settings = settings
        self.labelFile = labelFile
        chosenUID = settings.string(forKey: Self.deviceKey)
        deviceUID = chosenUID
        recordInputs = savedRecordInputs
        let saved = settings.integer(forKey: Self.runUpKey)
        if Self.runUps.contains(saved) { runUp = saved }
        sectionCues = settings.string(forKey: Self.sectionCuesKey).flatMap(SectionCues.init) ?? .none
        engine?.setSectionCues(sectionCues)
        listRecentSongs()
        engine?.onTake = { [weak self] report in
            MainActor.assumeIsolated { self?.takeEnded(report) }
        }
        controls = ControlMap(saved: settings.dictionary(forKey: Self.controlsKey) as? [String: String] ?? [:])
        engine?.onControl = { [weak self] id, value in
            MainActor.assumeIsolated { self?.moved(id, to: value) }
        }
        engine?.onSong = { [weak self] report in
            MainActor.assumeIsolated { self?.heardOf(report) }
        }
        engine?.loadLabels(from: labelFile) { [weak self] outcome in
            // Without its labels the engine takes every channel for unknown,
            // which is safe, but the file must not be written over.
            MainActor.assumeIsolated {
                self?.labelsLoaded = outcome.isOK
                self?.labelsAnswered = true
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
        if learning != nil {
            learningLeft -= seconds
            if learningLeft <= 0 { learning = nil }
        }
        if let rests = levelRests, !holdingLevel {
            levelRests = rests - seconds
            if rests <= seconds { endLevelChange() }
        }
        if let file { set(\.saveState, waitingForDisk ? .saving : file.saveState) }
        guard let engine else { return set(\.state, .failed) }
        let listsChanged = engine.poll()
        // It said all it had to say about the take before it failed.
        if state == .failed, let take, recording != .finishing {
            take.notes ? notesEnded(Engine.Outcome(code: TONEWOOD_CODE_INTERNAL, text: "")) : takeEnded(TakeReport())
        }
        if state == .failed, keeping, !waitingForDisk {
            nothingKept(Engine.Outcome(code: TONEWOOD_CODE_INTERNAL, text: "The audio engine stopped."))
        }
        guard let status = engine.status() else { return }
        if listsChanged || status.listGeneration != listGeneration {
            listGeneration = status.listGeneration
            set(\.devices, engine.devices())
            set(\.labels, engine.labels())
        }
        if status.state == .faulted(.unplugged), state != status.state { devicesDue = true }
        transport = status.transport
        // Back from the last pass.
        if take == nil, let end = repeated?.upperBound, transport.frame < end { repeated = nil }
        latency = status.latency
        lostFrames = status.lostFrames
        if case .countIn = recording { set(\.recording, .countIn(status.countIn)) }
        set(\.state, status.state)
        set(\.playing, status.state == .open && status.transport.playing)
        // For a take of sound the engine says that it has ended.
        if status.state != .open, take?.notes == true, recording == .on {
            take?.interrupted = true
            stopRecording()
        }
        set(\.speakersMuted, status.speakersMuted)
        set(\.simulated, status.simulated)
        showPosition(at: now, seconds: seconds)
        followPunch(at: now)
        let before = waited
        waited = playing && recording == .off && status.transport.waiting ? waited + seconds : 0
        if before < 1, waited >= 1 { say("Reading the song's recordings…") }
        var level = self.level
        let peaks = status.inputPeaks
        level.update(
            peak: recordInputs.map { peaks.indices.contains($0) ? peaks[$0] : 0 }.max() ?? 0, seconds: seconds)
        set(\.level, level)
        var levels = inputLevels.count == peaks.count ? inputLevels : peaks.map { _ in InputLevel() }
        for (input, peak) in peaks.enumerated() { levels[input].update(peak: peak, seconds: seconds) }
        set(\.inputLevels, levels)
        // Relabelled channels count from the next open.
        if status.needsReopen, status.state == .open { reopen() }
        if devicesDue, recording == .off {
            devicesDue = false
            engine.refreshDevices()
        }
        followDevices()
    }

    /// Observers are told of every assignment, so only make real ones.
    private func set<Value: Equatable>(_ path: ReferenceWritableKeyPath<AppModel, Value>, _ value: Value) {
        if self[keyPath: path] != value { self[keyPath: path] = value }
    }

    /// Where the playhead is at a time on `Engine.hostTime`'s clock.
    public func place(at time: UInt64) -> SongPlace {
        var frame = transport.frame(at: time)
        if let repeated, frame >= Double(repeated.upperBound) {
            let start = Double(repeated.lowerBound)
            frame = start + (frame - start).truncatingRemainder(dividingBy: Double(repeated.count))
        }
        return file?.place(atFrame: frame, sampleRate: transport.sampleRate)
            ?? meter.place(atFrame: frame, sampleRate: transport.sampleRate)
    }

    private func showPosition(at time: UInt64, seconds: Double) {
        let place = place(at: time)
        set(\.position, place.position)
        playhead = place.bars
        set(\.prompt, .at(playhead, in: sections))
        if let heading {
            // Until the engine has moved it, the playhead is where it was.
            guard place.position.bar - 1 == heading.bar || heading.seconds <= 0 else {
                self.heading?.seconds -= seconds
                return
            }
            self.heading = nil
        }
        if isPlayheadInView {
            set(\.following, true)
        } else if following {
            view(from: Double(place.position.bar - 1))
        }
    }

    // MARK: Moving along the timeline

    /// The first bar that shows, if only in part, from 0.
    public var firstBar: Int { Int(viewStart) }

    private var isPlayheadInView: Bool {
        playhead >= viewStart && playhead < viewStart + Double(Timeline.barsInView)
    }

    /// At its furthest, only the last bar still shows.
    private var lastStart: Double { Double(max(0, songBars - 1, Int(playhead))) }

    private func view(from start: Double) {
        let before = firstBar
        set(\.viewStart, start)
        if firstBar != before { showBars() }
    }

    /// Moves the view and not the playhead: to later bars if `points` is above
    /// 0, on a timeline `width` points wide.
    public func scroll(byPoints points: Double, width: Double) {
        guard width > 0 else { return }
        let bars = points / width * Double(Timeline.barsInView)
        view(from: min(max(0, viewStart + bars), lastStart))
        heading = nil
        set(\.following, isPlayheadInView)
    }

    public func showPlayhead() {
        if !isPlayheadInView { view(from: playhead.rounded(.down)) }
        set(\.following, true)
    }

    /// Moves the playhead to a bar, from 1, and shows it.
    public func go(toBar bar: Int) {
        guard notRecording() else { return }
        let bar = max(0, bar - 1)
        if Double(bar) < viewStart || Double(bar) >= viewStart + Double(Timeline.barsInView) { view(from: Double(bar)) }
        movePlayhead(to: bar)
    }

    /// Moves the playhead to where a section starts, and shows what follows.
    public func go(to section: SongSection) {
        guard notRecording() else { return }
        view(from: Double(section.firstBar - 1))
        movePlayhead(to: section.firstBar - 1)
    }

    /// From where the playhead is, or is on its way to.
    public func goToNextSection() {
        guard !sections.isEmpty else { return say("This song has no sections.") }
        if let next = sections.first(where: { $0.firstBar > playheadBar }) { go(to: next) }
    }

    /// To the start of this one first, unless the playhead is in its first bar.
    public func goToPreviousSection() {
        guard !sections.isEmpty else { return say("This song has no sections.") }
        if let previous = sections.last(where: { $0.firstBar < playheadBar }) { go(to: previous) }
    }

    /// From 1.
    private var playheadBar: Int { (heading?.bar ?? Int(playhead)) + 1 }

    private func movePlayhead(to bar: Int) {
        guard isReady else {
            set(\.following, isPlayheadInView)
            return say("The playhead can't move yet. Set up your inputs and outputs first.")
        }
        heading = (bar, 1)
        set(\.following, true)
        engine?.locate(frame(ofBar: bar)) { [weak self] outcome in
            MainActor.assumeIsolated {
                guard let self, !outcome.isOK else { return }
                self.heading = nil
                self.set(\.following, self.isPlayheadInView)
                self.report(outcome, "The playhead did not move.")
            }
        }
    }

    /// The very frame a bar starts on, or its first click would be cut.
    private func frame(ofBar bar: Int) -> UInt64 {
        let rate = transport.sampleRate
        guard let file, let page = file.page(from: bar) else {
            return UInt64((Double(bar * Meter.beatsPerBar) * 60 / meter.bpm * rate).rounded(.up))
        }
        var frame = max(0, (page.start * rate / SongFile.layoutRate).rounded() - 2)
        for _ in 0..<4 {
            guard let place = file.place(atFrame: frame, sampleRate: rate), place.position.bar <= bar else { break }
            frame += 1
        }
        return UInt64(frame)
    }

    private func showBars() {
        set(\.beatsInBars, file?.beatsInBars(from: firstBar, count: Timeline.barsShown) ?? Self.steadyBars)
        page = file?.page(from: firstBar)
        showRecordings()
    }

    // MARK: Recordings on the timeline

    var shownPage: TimelinePage? { page }

    /// From the bar the playhead is in.
    var pageHere: TimelinePage? { file?.page(from: Int(playhead)) }
    var beatsHere: Int { file?.beatsInBars(from: Int(playhead), count: 1)?.first ?? Meter.beatsPerBar }

    func blocks(on page: TimelinePage) -> [RecordingBlock] {
        guard let song else { return [] }
        return RecordingBlock.all(song: song, layout: layout, page: page, waveforms: waveforms, open: openParts)
    }

    /// What a drag did from now on is undone apart from what it did before.
    func endDrag() { file?.endDrag() }

    func showRecordings() {
        showTakes()
        set(\.playedNotes, page.map { NoteBlock.all(layout.noteClips, page: $0, open: openParts) } ?? [])
        guard let page else { return set(\.recordings, []) }
        var shown = blocks(on: page)
        // As it would be if it were let go of now.
        if let shaping, !shaping.givenUp, let shape = shaping.shape,
            let index = shown.firstIndex(where: {
                $0.id == shaping.grip.block.id && $0.row == shaping.grip.block.row
            })
        {
            // Over what it would replace.
            shown.append(shown.remove(at: index).shaped(shape, on: page))
        }
        set(\.recordings, shown)
    }

    private func showTakes() {
        guard let song, let page else { return set(\.takes, []) }
        set(\.takes, TakeLane.all(of: selectedPart, song: song, layout: layout, page: page, waveforms: waveforms))
    }

    /// The outline of one take, on a timeline as high as its lane.
    public func outline(of lane: TakeLane, on timeline: Timeline) -> [Quad] {
        timeline.background(
            beatsInBars: beatsInBars, parts: [BandPart(id: lane.id, name: lane.name, color: part.color)],
            selected: 0, page: page, blocks: lane.blocks, waveforms: waveforms)
    }

    // MARK: Choosing bars, and takes for them

    /// Chooses bars, from 1, in either order.
    public func choose(bars from: Int, to: Int) {
        guard song != nil, notRecording() else { return }
        set(\.stretch, max(1, min(from, to))...max(1, from, to))
    }

    public func forgetBars() {
        guard notRecording() else { return }
        set(\.stretch, nil)
    }

    /// Whether to record the chosen bars over and over until stopped.
    public func setRepeats(_ on: Bool) {
        guard notRecording() else { return }
        set(\.repeats, on)
    }

    /// Of the selected part.
    public var takeCount: String { takes.count == 1 ? "1 take" : "\(takes.count) takes" }

    public static let runUps = 1...4

    public func setRunUp(_ bars: Int) {
        guard Self.runUps.contains(bars), notRecording() else { return }
        runUp = bars
        settings.set(bars, forKey: Self.runUpKey)
    }

    static func name(of bars: ClosedRange<Int>) -> String {
        bars.count == 1 ? "bar \(bars.lowerBound)" : "bars \(bars.lowerBound) to \(bars.upperBound)"
    }

    public var stretchName: String? { stretch.map(Self.name(of:)) }

    /// The nearest beat to a place in the bars that show.
    public func beat(near bar: Double) -> Double {
        let whole = max(0, bar.rounded(.down))
        let index = Int(whole) - firstBar
        let beats = Double(max(1, beatsInBars.indices.contains(index) ? beatsInBars[index] : Meter.beatsPerBar))
        return whole + ((bar - whole) * beats).rounded() / beats
    }

    /// Has a take of the selected part heard from one place in the bars that
    /// show to another, in either order, to the nearest beats.
    public func choose(take id: TakeLane.ID, from: Double, to: Double) {
        guard let page else { return }
        let (first, last) = (beat(near: min(from, to)), beat(near: max(from, to)))
        guard first < last else { return }
        choose(id, fromFrame: page.frame(atBar: first), toFrame: page.frame(atBar: last))
    }

    /// Has a take heard in the chosen bars, or without any wherever it was
    /// played.
    public func choose(take id: TakeLane.ID) {
        let places = layout.takes.filter { $0.id == id }
        guard let first = places.map(\.start).min(), let last = places.map(\.end).max() else { return }
        guard let stretch else { return choose(id, fromFrame: Double(first), toFrame: last) }
        guard let from = file?.page(from: stretch.lowerBound - 1), let to = file?.page(from: stretch.upperBound)
        else { return }
        choose(id, fromFrame: from.start, toFrame: to.start)
    }

    /// Between frames of the layout.
    private func choose(_ id: TakeLane.ID, fromFrame from: Double, toFrame to: Double) {
        guard let take = song?.takes.first(where: { $0.id == id }) else { return }
        // It would be heard twice, there and in the part.
        if let lane = laneOf(take: id) {
            return tell("\(take.name) is in the lane \(lane.name). Take it out of the lane to use bits of it.")
        }
        let speed = Double(take.sampleRate) / SongFile.layoutRate
        let frames = UInt64((max(0, from) * speed).rounded())..<UInt64((max(0, from, to) * speed).rounded())
        change { $0.choose(take, in: frames) }
    }

    /// Everything on the timeline but its playhead.
    public func background(of timeline: Timeline) -> [Quad] {
        timeline.background(
            beatsInBars: beatsInBars, parts: parts, selected: selectedPart, page: page, blocks: recordings,
            notes: playedNotes, waveforms: waveforms, open: openLanes)
    }

    /// Peaks read at a time: some 20 seconds of sound.
    private static let peaksAtOnce = 4096

    /// Reads on until the outline of every recording in use is there, one
    /// piece at a time, so that nothing else waits long for the disk.
    private func readOutlines() {
        guard !readingOutlines, let file, let take = nextToRead() else { return }
        readingOutlines = true
        let waveform = waveforms[take.id] ?? Waveform(take: take)
        let (first, opened) = (waveform.peaks.count, songsOpened)
        let count = min(Self.peaksAtOnce, waveform.peakCount - first)
        // Only the block holds on to the file, so that it is closed before
        // whatever comes next on this queue, such as opening it again.
        disk.async { [weak self] in
            let read = file.peaks(of: take.id, from: first, count: count)
            Task { @MainActor in self?.took(read, of: take, from: first, opened: opened) }
        }
    }

    /// What is on screen comes first.
    private func nextToRead() -> Song.Take? {
        guard let song else { return nil }
        let playing = Set(layout.clips.map(\.id))
        let used = Set(song.clips.filter { playing.contains($0.id) }.map(\.take))
            .union(layout.takes.filter { $0.part == selectedPart }.map(\.id))
        let shown = Set(recordings.flatMap(\.clips).map(\.take) + takes.filter { !$0.blocks.isEmpty }.map(\.id))
        let waiting = song.takes.filter {
            used.contains($0.id) && !(waveforms[$0.id] ?? Waveform(take: $0)).isRead
        }
        return waiting.first { shown.contains($0.id) } ?? waiting.first
    }

    func took(
        _ read: Result<[SIMD2<Float>], SongFile.Problem>, of take: Song.Take, from first: Int, opened: Int
    ) {
        readingOutlines = false
        // Undo may have taken the recording away meanwhile, and redo brought
        // it back with nothing read.
        if opened == songsOpened, song?.takes.contains(take) == true,
            (waveforms[take.id]?.peaks.count ?? 0) == first
        {
            var waveform = waveforms[take.id] ?? Waveform(take: take)
            switch read {
            case .success(let peaks): waveform.peaks += peaks
            case .failure(let problem): waveform = Waveform(take: take, problem: problem)
            }
            // The passes of a loop share a file, which need be read only once.
            for same in song?.takes ?? [] where same.file == take.file {
                waveforms[same.id] = Waveform(take: same, peaks: waveform.peaks, problem: waveform.problem)
            }
            if waveform.problem != nil { showRecordings() }
            outlinesRead += 1
        }
        readOutlines()
    }

    // MARK: The audio device

    /// Whether there is a device to play through right now.
    public var isReady: Bool { state == .open && !reopening }

    public var device: AudioDevice? { AudioDevice.find(deviceUID, in: devices)?.device }

    /// What is heard through, without the mic beside it.
    public var output: AudioDevice? { AudioDevice.find(deviceUID, in: devices)?.output }

    /// The mic beside an output that has no inputs of its own.
    public var mic: AudioDevice? { AudioDevice.find(deviceUID, in: devices)?.mic }

    /// What can be chosen for it, and whether that works with the output.
    public var mics: [(device: AudioDevice, fits: Bool)] {
        guard let output, output.inputs == 0 else { return [] }
        return devices.filter(\.isMic).map { ($0, output.joined(with: $0) != nil) }
    }

    /// Sings or plays into `mic` from now on, or into nothing.
    public func use(mic: AudioDevice?) {
        guard let output, mic != self.mic, !reopening, notRecording() else { return }
        var uid = output.uid
        if let mic {
            guard let pair = output.joined(with: mic) else {
                return say("\(mic.name) can't be used with \(output.name): they have no sample rate in common.")
            }
            uid = pair.uid
        }
        var mics = micOfEachOutput
        mics[output.uid] = mic?.uid
        settings.set(mics, forKey: Self.micsKey)
        choose(uid, name: output.name)
    }

    private var micOfEachOutput: [String: String] {
        settings.dictionary(forKey: Self.micsKey) as? [String: String] ?? [:]
    }

    /// Such as the Mac's own speakers: it plays, and only notes can be kept.
    public var hasNoInputs: Bool { device?.inputs == 0 }

    public var notice: Notice? {
        // Work that could be lost comes first.
        if case .failed(let reason) = saveState, song != nil {
            return Notice(
                title: "Your latest changes aren't saved.",
                detail: "Nothing more can be changed until they are. \(reason)", fix: .saveAgain)
        }
        return deviceNotice ?? songNotice ?? unheard ?? awayNotice
    }

    /// The chosen device isn't there, and another is used meanwhile.
    private var awayNotice: Notice? {
        guard !awayDismissed, isReady, let chosenUID, chosenUID != deviceUID, let output else { return nil }
        if AudioDevice.outputUID(of: chosenUID) == output.uid {
            return Notice(
                title: "Your microphone isn't connected.",
                detail: "You can play through \(output.name), but not record sound until the mic is back.", fix: .dismiss)
        }
        let name = settings.string(forKey: Self.deviceNameKey) ?? "What you usually play through"
        return Notice(
            title: "\(name) isn't connected.",
            detail: "Playing through \(output.name) until it is back.", fix: .dismiss)
    }

    private var deviceNotice: Notice? {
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
        guard fix == .dismiss || notRecording() else { return }
        switch fix {
        case .reopen: reopen()
        case .setUp: setUp()
        case .saveAgain: save()
        case .dismiss:
            if songNotice != nil {
                songNotice = nil
            } else if unheard != nil {
                unheard = nil
            } else {
                awayDismissed = true
            }
        }
    }

    public func setUp(_ page: SetupPage = .sound) {
        guard notRecording() else { return }
        setupPage = page
        palette = nil
        settingUp = true
        engine?.refreshDevices()
    }

    /// Devices came or went. The engine is asked which, once no take is running.
    public func devicesChanged() { devicesDue = true }

    /// Uses `device` from now on, with the mic it was last used with.
    public func use(_ device: AudioDevice) {
        guard device.isUsable, !reopening, notRecording() else { return }
        var uid = device.uid
        if device.inputs == 0, let mic = micOfEachOutput[device.uid] {
            uid = AudioDevice.pairUID(output: device.uid, mic: mic)
        }
        choose(uid, name: device.name)
    }

    private func choose(_ uid: String, name: String) {
        chosenUID = uid
        awayDismissed = false
        settings.set(uid, forKey: Self.deviceKey)
        settings.set(name, forKey: Self.deviceNameKey)
        switchTo(bestDevice?.uid ?? uid)
        reopen()
    }

    private var bestDevice: AudioDevice? { AudioDevice.best(chosenUID, in: devices, standIn: standIn) }

    private func switchTo(_ uid: String) {
        deviceUID = uid
        recordInputs = savedRecordInputs
    }

    /// Opens the chosen device once the engine has listed it, plays through
    /// another while it is away, and goes back to it. Never while the song
    /// plays or records. A label file that is still loading would only make it
    /// open twice.
    private func followDevices() {
        guard labelsAnswered, !reopening, !playing, recording == .off, !keeping, let best = bestDevice
        else { return }
        if !triedSavedDevice {
            guard state == .closed else { return }
            triedSavedDevice = true
            switchTo(best.uid)
            open(best)
        } else if best.uid != deviceUID {
            awayDismissed = false
            let kept = Kept(heard: [], transport: transport)
            switchTo(best.uid)
            reopen(keeping: kept)
        }
    }

    /// `keeping` what the player set up, for a change that isn't about that.
    private func reopen(keeping kept: Kept? = nil) {
        guard let engine, !reopening else { return }
        triedSavedDevice = true
        reopening = true
        openRate = nil
        forgetUnheard()
        engine.close { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                if let device = self.device {
                    self.open(device, keeping: kept)
                } else {
                    self.reopening = false
                    self.say("The interface isn't there. Check its cable and power.")
                    engine.refreshDevices()
                }
            }
        }
    }

    /// What closing the interface would forget.
    private struct Kept {
        var heard: Set<Int>
        var transport: Transport
    }

    private func open(_ device: AudioDevice, keeping kept: Kept? = nil) {
        reopening = true
        heard = []
        labelWhatIsKnown(of: device)
        let rate = rate(for: device)
        engine?.open(device, rate: rate, recording: device.inputs > 0 ? recordInputs : []) { [weak self] outcome in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.reopening = false
                guard outcome.isOK else {
                    return self.say("\(device.name) could not be opened. \(outcome.text)")
                }
                self.openRate = rate
                self.engine?.setTempo(self.meter.bpm)
                self.sendHeadphones()
                if let kept {
                    kept.heard.forEach { self.setHeard(true, input: $0) }
                    let frame = Double(kept.transport.frame) * Double(rate) / kept.transport.sampleRate
                    self.engine?.locate(UInt64(frame.rounded()))
                }
                self.followSongRate()
            }
        }
    }

    /// The song's, so that its recordings need not be converted and more can be
    /// added, or else the interface's own.
    private func rate(for device: AudioDevice) -> UInt32 {
        guard let rates = song?.sampleRates, rates.count == 1, let rate = rates.first,
            device.supports(rate: rate)
        else { return device.preferredRate }
        return rate
    }

    /// Opens the interface again if the song needs another rate and it has it.
    private func followSongRate() {
        // One that stopped is for the user to connect again, at that rate.
        if case .faulted = state { return }
        guard !reopening, let device, let openRate, let rates = song?.sampleRates,
            !rates.contains(openRate), rates.contains(rate(for: device))
        else { return }
        reopen()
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

    public func setUse(_ use: ChannelUse, channel: Int) { setUse(use, channels: [channel]) }

    /// What `channels` are for, such as both sides of a pair of headphones.
    public func setUse(_ use: ChannelUse, channels: [Int]) {
        guard let deviceUID else { return }
        relabel(
            channels.flatMap { channel in
                var label = ChannelLabel(deviceUID: deviceUID, channel: channel, name: "", use: use)
                label.name = latestLabel(channel, input: label.isInput)?.name ?? channelName(channel, input: label.isInput)
                guard !label.isInput else { return [label] }
                // The same headphones, alone or with another mic.
                let same = labels.filter {
                    !$0.isInput && $0.channel == channel && $0.deviceUID != deviceUID
                        && AudioDevice.outputUID(of: $0.deviceUID) == AudioDevice.outputUID(of: deviceUID)
                }
                return [label] + same.map { ChannelLabel(deviceUID: $0.deviceUID, channel: channel, name: $0.name, use: use) }
            })
    }

    /// The longest name for an input, which still has to fit beside others.
    private static let longestName = 40

    /// Calls an input `name` from now on, or by its number again if that is empty.
    public func setName(_ name: String, input channel: Int) {
        guard let deviceUID else { return }
        let text = String(name.trimmingCharacters(in: .whitespacesAndNewlines).prefix(Self.longestName))
        let new = text.isEmpty ? "Input \(channel + 1)" : text
        let now = latestLabel(channel, input: true)
        guard new != now?.name ?? channelName(channel, input: true) else { return }
        relabel([ChannelLabel(deviceUID: deviceUID, channel: channel, name: new, use: now?.use ?? .input(.unknown))])
    }

    /// Counts what was said a moment ago, so that one change doesn't undo another.
    private func latestLabel(_ channel: Int, input: Bool) -> ChannelLabel? {
        sentLabels.last { $0.deviceUID == deviceUID && $0.channel == channel && $0.isInput == input }
            ?? label(channel, input: input)
    }

    private func relabel(_ new: [ChannelLabel]) {
        guard engine != nil, notRecording() else { return }
        guard labelsLoaded else {
            return say("Not changed: your saved names for inputs and outputs could not be read.")
        }
        save(new)
    }

    private func save(_ new: [ChannelLabel]) {
        guard let engine, !new.isEmpty else { return }
        for label in new {
            sentLabels.append(label)
            engine.setLabel(label) { [weak self] outcome in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    if let first = self.sentLabels.firstIndex(of: label) { self.sentLabels.remove(at: first) }
                    self.report(outcome, "That could not be changed.")
                }
            }
        }
        let folder = labelFile.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        engine.saveLabels(to: labelFile) { [weak self] outcome in
            MainActor.assumeIsolated { self?.report(outcome, "Your inputs and outputs could not be saved.") }
        }
    }

    /// Labels what needs no asking, where the user has said nothing.
    private func labelWhatIsKnown(of device: AudioDevice) {
        if labelsLoaded { save(device.knownLabels(besides: labels)) }
    }

    /// The outputs by stereo pair, or one by one where left and right differ.
    public var outputGroups: [[Int]] {
        let count = device?.outputs ?? 0
        return stride(from: 0, to: count, by: 2).flatMap { first -> [[Int]] in
            guard first + 1 < count else { return [[first]] }
            return outputRole(first) == outputRole(first + 1) ? [[first, first + 1]] : [[first], [first + 1]]
        }
    }

    public func name(ofOutputs channels: [Int]) -> String {
        guard channels.count == 2 else { return channelName(channels[0], input: false) }
        return "Outputs \(channels[0] + 1) and \(channels[1] + 1)"
    }

    /// Nobody has said yet what the only outputs there are feed.
    public var asksWhatOutputsFeed: Bool {
        isReady && device?.outputs == 2 && outputRole(0) == .unknown && outputRole(1) == .unknown
    }

    /// Everything known is a speaker, which a live mic silences.
    public var hasOnlySpeakers: Bool {
        guard let count = device?.outputs, count > 0 else { return false }
        return (0..<count).allSatisfy { outputRole($0) == .speakers }
    }

    /// What is heard through a device in the list, if the user has said so.
    public func whatItFeeds(_ device: AudioDevice) -> String? {
        let roles = labels.compactMap { label -> OutputRole? in
            guard case .output(let role) = label.use, AudioDevice.outputUID(of: label.deviceUID) == device.uid
            else { return nil }
            return role
        }
        let feeds = [OutputRole.speakers, .headphones].filter(roles.contains)
        return feeds.isEmpty ? nil : feeds.map(\.title).joined(separator: " and ")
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

    /// Chimes, or a voice that says the section's name and counts.
    public func setSectionCues(_ cues: SectionCues) {
        sectionCues = cues
        settings.set(cues.rawValue, forKey: Self.sectionCuesKey)
        engine?.setSectionCues(cues)
        speakSections()
    }

    /// Until a word has been spoken, there is a chime in its place.
    private func speakSections() {
        guard sectionCues == .voice, let speak, let engine, !sections.isEmpty else { return }
        for word in sections.map(\.name) + (2...Self.mostCounted).map(String.init)
        where spoken.insert(word).inserted {
            speak(word) { samples, rate in
                if !samples.isEmpty { engine.addCueWord(word, samples: samples, sampleRate: rate) }
            }
        }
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

    // MARK: The song

    public var songURL: URL? { file?.url }

    public var parts: [BandPart] { song.map { BandPart.all(in: $0.parts) } ?? BandPart.ofNewSong }

    /// The part being edited.
    public var part: BandPart { parts.first { $0.id == selectedPart } ?? parts[0] }

    // MARK: Mute, solo and level

    public func setMuted(_ on: Bool, _ part: BandPart) {
        edit(.mute(part, on))
    }

    public func setSolo(_ on: Bool, _ part: BandPart) {
        edit(.solo(part, on))
    }

    /// While a slider is held, of a level, the tone or an instrument, everything it does is
    /// one undo step.
    public func holdLevel(_ held: Bool) {
        // Taken hold of again soon after the arrow keys moved it.
        if held != holdingLevel { endLevelChange() }
        holdingLevel = held
    }

    /// Takes where a slider was moved to, in dB.
    public func moveLevel(of part: BandPart, to level: Double) {
        setLevel(of: part, to: moved(part.level, to: level, in: BandPart.levels, by: BandPart.levelStep))
    }

    /// Where a slider at `old` is after it was moved to `new`.
    func moved(_ old: Double, to new: Double, in range: ClosedRange<Double>, by step: Double) -> Double {
        var to = (new / step).rounded() * step
        // An arrow key may move a slider by less than a step.
        let shown = min(max(old, range.lowerBound), range.upperBound)
        if !holdingLevel, to == old, new != shown { to += new > shown ? step : -step }
        return min(max(to, range.lowerBound), range.upperBound)
    }

    /// One dB up or down, as far as the slider goes.
    public func turn(_ part: BandPart, up: Bool) {
        let range = BandPart.levels
        guard up ? part.level < range.upperBound : part.level > range.lowerBound else { return }
        setLevel(of: part, to: min(max(part.level + (up ? 1 : -1), range.lowerBound), range.upperBound))
    }

    private func setLevel(of part: BandPart, to level: Double) {
        guard level != part.level else { return }
        rest()
        edit(.level(part, centiDb: Int((level * 100).rounded())))
    }

    /// A control was moved. Left alone for a while, it counts as set.
    func rest() { levelRests = Self.levelRest }

    private func endLevelChange() {
        levelRests = nil
        file?.endDrag()
    }

    // MARK: Tone

    /// The Tone Strip's sliders for the part being edited; none without a song.
    public var tone: [ToneControl] {
        guard let parts = song?.parts, let part = parts.first(where: { $0.id == part.id }) else { return [] }
        return ToneControl.all(of: part, in: parts)
    }

    /// What has been done to the part's tone, in a line.
    public var toneSummary: String {
        tone.filter { $0.value != 0 }.map { "\($0.name) \($0.text)" }.joined(separator: " · ")
    }

    /// Takes where a slider of the Tone Strip was moved to. `holdLevel` says
    /// when it is held.
    public func moveTone(_ goal: ToneGoal, to value: Double) {
        guard let parts = song?.parts, let part = parts.first(where: { $0.id == part.id }),
            let control = tone.first(where: { $0.id == goal })
        else { return }
        let new = moved(control.value, to: value, in: control.range, by: control.step)
        guard new != control.value else { return }
        rest()
        change { $0.edit(ToneEdit(part: part, parts: parts, control: control, value: new)) }
    }

    /// How far the EQ of the part being edited turns `count` pitches up or
    /// down, low to high, in dB.
    public func toneCurve(count: Int) -> [Double] {
        // Drawn again whenever the song changes.
        guard song != nil, let file else { return [] }
        return file.toneCurve(of: part.id, count: count)
    }

    /// Whether anything is recorded for a part, as sound or as notes.
    public func hasRecordings(_ part: BandPart) -> Bool {
        guard let song else { return false }
        return song.clips.contains { $0.part == part.id }
            || (song.noteClips ?? []).contains { $0.part == part.id }
    }

    /// Opens the song that was open when the app was last used.
    public func openLastSong() {
        guard file == nil, !waitingForDisk, let path = settings.string(forKey: Self.songKey) else { return }
        openSong(at: URL(fileURLWithPath: path))
    }

    /// Creates a song named after its file.
    public func newSong(at url: URL) {
        guard notRecording() else { return }
        let name = Self.name(of: url)
        if FileManager.default.fileExists(atPath: url.path) {
            return say("There is already something called “\(name)” there. Choose another name.")
        }
        guard !waitingForDisk else { return say(Self.stillWaiting) }
        change(to: url) { SongFile.create(at: url, title: name) } explain: {
            "“\(name)” could not be created. \($0.text)"
        }
    }

    public func openSong(at url: URL) {
        guard file?.url.standardizedFileURL != url.standardizedFileURL, notRecording() else { return }
        guard !waitingForDisk else { return nextSong = url }
        change(to: url) { SongFile.open(url) } explain: { Self.whyNotOpened(Self.name(of: url), $0) }
    }

    private static let stillWaiting = "Still waiting for the disk. Try again in a moment."

    public static func name(of url: URL) -> String { url.deletingPathExtension().lastPathComponent }

    private static func whyNotOpened(_ name: String, _ problem: SongFile.Problem) -> String {
        switch problem.code {
        case TONEWOOD_SONG_NOT_A_SONG: "“\(name)” is not a Tonewood song."
        case TONEWOOD_SONG_NEWER: "“\(name)” was saved by a newer Tonewood. Update this one to open it."
        case TONEWOOD_SONG_DAMAGED: "“\(name)” is damaged and can't be read. It was not changed."
        case TONEWOOD_SONG_IN_USE: "“\(name)” is already open in another Tonewood. Close it there first."
        default: "“\(name)” could not be opened. \(problem.text)"
        }
    }

    /// Puts the song that `make` returns in place of the open one, once that is
    /// saved.
    private func change(
        to url: URL, _ make: @escaping @Sendable () -> Result<SongFile, SongFile.Problem>,
        explain: @escaping (SongFile.Problem) -> String
    ) {
        waitForDisk { [file] () -> Result<SongFile, SongFile.Problem>? in
            if file?.save() != nil { return nil }
            return make()
        } then: { model, made in
            switch made {
            case .success(let new): model.show(new)
            case .failure(let problem): model.say(explain(problem))
            case nil:
                model.say("“\(Self.name(of: url))” was not opened, because the changes to this song aren't saved.")
            }
        }
    }

    /// Runs `work` where waiting does no harm, and `done` with its result.
    private func waitForDisk<Value: Sendable>(
        _ work: @escaping @Sendable () -> Value, then done: @escaping (AppModel, Value) -> Void
    ) {
        waitingForDisk = true
        Task {
            let value = await withCheckedContinuation { waiting in
                disk.async { waiting.resume(returning: work()) }
            }
            waitingForDisk = false
            done(self, value)
            if let next = nextSong {
                nextSong = nil
                openSong(at: next)
            }
        }
    }

    private func show(_ new: SongFile) {
        forgetUnheard()
        engine?.stop()
        engine?.locate(0)
        file = new
        (holdingLevel, levelRests) = (false, nil)
        songsOpened += 1
        lastTake = nil
        waveforms = [:]
        (playhead, heading) = (0, (0, 1))
        (viewStart, following) = (0, true)
        stretch = nil
        showsSongSettings = false
        (openParts, renamingLane) = ([], nil)
        soundParts = []
        songNotice = nil
        let found = refreshSong()
        selectedPart = parts[0].id
        remember(new.url)
        missingRecordings = found?.missingAudio.count ?? 0
        guard let found else { return }
        if !found.problems.isEmpty {
            songNotice = Notice(
                title: "Part of this song's file was damaged.",
                detail: "Check that nothing is missing. \(found.problems.joined(separator: ". "))", fix: .dismiss)
        } else if !found.missingAudio.isEmpty {
            let count = found.missingAudio.count
            songNotice = Notice(
                title: count == 1 ? "A recording is missing." : "\(count) recordings are missing.",
                detail: found.missingAudio.prefix(3).joined(separator: ", "), fix: .dismiss)
        } else if found.recoveredEdits > 0 {
            say("Your latest changes were brought back from before Tonewood last closed.")
        }
    }

    /// Takes in the song after it changed.
    @discardableResult private func refreshSong() -> SongFile.Contents? {
        guard let file, let contents = file.contents() else { return nil }
        set(\.song, contents.song)
        layout = file.layout() ?? SongFile.Layout(sections: [], clips: [])
        nextID = contents.nextId
        set(\.sections, layout.sections)
        set(\.prompt, .at(playhead, in: sections))
        let sound = (layout.clips.map(\.end) + layout.noteClips.map { Double($0.end) }).max().flatMap {
            file.place(atFrame: $0, sampleRate: SongFile.layoutRate)?.bars.rounded(.up)
        }
        set(\.songBars, max(sections.map { $0.firstBar - 1 + $0.bars }.max() ?? 0, Int(sound ?? 0)))
        // The song may have got shorter.
        set(\.viewStart, min(viewStart, lastStart))
        // An undone recording's number may be given to another.
        waveforms = waveforms.filter { id, waveform in
            contents.song.takes.first { $0.id == id }.map { $0 == waveform.take } ?? false
        }
        set(\.undoLabel, contents.undo)
        set(\.redoLabel, contents.redo)
        set(\.saveState, file.saveState)
        if !parts.contains(where: { $0.id == selectedPart }) { selectedPart = parts[0].id }
        giveSong(file)
        playSelectedPart()
        speakSections()
        followSongRate()
        showBars()
        readOutlines()
        return contents
    }

    private func giveSong(_ file: SongFile) {
        engine?.setSong(file) { [weak self] outcome in
            MainActor.assumeIsolated { self?.report(outcome, "The click can't follow this song.") }
        }
    }

    /// Has the keyboards play the selected part as they are played. One that is
    /// named after keys and has no instrument yet is an electric piano.
    private func playSelectedPart() {
        let orPiano = part.isForKeys
        guard livePart?.id != selectedPart || livePart?.orPiano != orPiano else { return }
        livePart = (selectedPart, orPiano)
        engine?.setLivePart(selectedPart, orPiano: orPiano) { [weak self] outcome in
            MainActor.assumeIsolated { self?.report(outcome, "The keyboard can't play this part.") }
        }
    }

    private func forgetUnheard() {
        unheard = nil
        toldUnheard = nil
    }

    /// Takes in what became of the song's recordings in the engine.
    private func heardOf(_ report: SongReport) {
        // Still about the interface as it was before.
        guard !reopening, song != nil else { return }
        var notice: Notice?
        switch report.code {
        case TONEWOOD_CODE_OK where report.silent > (missingRecordings > 0 ? report.missing : 0):
            notice = Notice(
                title: report.silent == 1
                    ? "A recording can't be played." : "\(report.silent) recordings can't be played.",
                detail: report.text, fix: .dismiss)
        case TONEWOOD_CODE_OK where report.libraries > 0:
            notice = Notice(
                title: report.libraries == 1
                    ? "The samples for an instrument can't be played."
                    : "The samples for \(report.libraries) instruments can't be played.",
                detail: "\(report.text.prefix(1).uppercased())\(report.text.dropFirst()).", fix: .dismiss)
        case TONEWOOD_CODE_OK:
            break
        case TONEWOOD_CODE_SONG_RATE:
            notice = Notice(
                title: "This song's recordings can't be played.",
                detail: "\(report.text.prefix(1).uppercased())\(report.text.dropFirst()).", fix: .dismiss)
        default:
            notice = Notice(
                title: "This song can't be played as it is now.", detail: report.text, fix: .dismiss)
        }
        // Each edit tells it again; once dismissed it stays away.
        if notice != toldUnheard {
            toldUnheard = notice
            unheard = notice
        }
    }

    private func remember(_ url: URL) {
        settings.set(url.path, forKey: Self.songKey)
        let others = (settings.stringArray(forKey: Self.recentKey) ?? []).filter { $0 != url.path }
        settings.set(Array(([url.path] + others).prefix(10)), forKey: Self.recentKey)
        listRecentSongs()
    }

    /// Those on a drive that isn't there come back with it.
    private func listRecentSongs() {
        recentSongs = (settings.stringArray(forKey: Self.recentKey) ?? [])
            .filter { FileManager.default.fileExists(atPath: $0) }
            .map { URL(fileURLWithPath: $0) }
    }

    public func edit(_ edit: SongEdit) {
        change { $0.edit(edit) }
    }

    public func undo() {
        let label = undoLabel
        if change({ $0.undo() }), let label { say("Undone: \(label)") }
    }

    public func redo() {
        let label = redoLabel
        if change({ $0.redo() }), let label { say("Done again: \(label)") }
    }

    /// Returns whether the song changed.
    @discardableResult func change(_ make: (SongFile) -> SongFile.Problem?) -> Bool {
        guard let file else {
            say("Open a song first.")
            return false
        }
        guard notRecording() else { return false }
        // The song is locked while it is written.
        guard !waitingForDisk else {
            say(Self.stillWaiting)
            return false
        }
        let problem = make(file)
        switch problem?.code {
        case nil: break
        case TONEWOOD_SONG_NOTHING: say("Nothing to undo or redo.")
        case TONEWOOD_SONG_NOT_SAVED: say("Not changed, because earlier changes aren't saved yet.")
        case TONEWOOD_SONG_HISTORY_LOST: say("That can't be undone any more. The song has not changed.")
        default: say("Not changed: \(problem?.text ?? "").")
        }
        refreshSong()
        return problem == nil
    }

    /// Takes a tempo as typed, such as "92.5".
    public func setTempo(_ typed: String) {
        guard let tempo = Self.tempo(typed) else { return say("A tempo is a number from 20 to 400.") }
        change { $0.edit(.tempo(milliBpm: tempo), tempoOperations(tempo)) }
    }

    static func tempo(_ typed: String) -> Int? {
        let number = typed.replacingOccurrences(of: ",", with: ".").trimmingCharacters(in: .whitespaces)
        guard let bpm = Double(number), (20...400).contains(bpm) else { return nil }
        return Int((bpm * 1000).rounded())
    }

    public func setTitle(_ typed: String) {
        let title = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        if !title.isEmpty, title != song?.title { edit(.title(title)) }
    }

    /// Songs save themselves; this is for trying again, and for the habit.
    public func save() {
        guard let file else { return say("Open a song first.") }
        guard notRecording(), !waitingForDisk else { return }
        waitForDisk {
            file.save()
        } then: { model, problem in
            model.refreshSong()
            model.say(problem == nil ? "Saved. Tonewood saves every change by itself." : "Still not saved.")
        }
    }

    /// Saves before the app quits, first ending a take. `done` gets what is wrong
    /// if changes would be lost.
    public func finish(_ done: @escaping (String?) -> Void) {
        if take != nil {
            afterTake = { [weak self] in self?.finish(done) }
            return stopRecording()
        }
        if keeping {
            afterTake = { [weak self] in self?.finish(done) }
            return
        }
        guard let file else { return done(nil) }
        waitForDisk {
            file.save()
        } then: { _, problem in
            done(problem?.text)
        }
    }

    // MARK: Transport

    public func playOrStop() {
        guard recording == .off else { return stopRecording() }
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

    public func goToStart() { go(toBar: 1) }

    // MARK: Recording

    private var savedRecordInputs: [Int] {
        let saved = settings.dictionary(forKey: Self.recordInputsKey) as? [String: [Int]]
        return saved?[deviceUID ?? ""] ?? [0]
    }

    /// Each input, and each pair for stereo.
    public var recordChoices: [[Int]] {
        let count = device?.inputs ?? 0
        return (0..<count).map { [$0] } + stride(from: 0, to: count - 1, by: 2).map { [$0, $0 + 1] }
    }

    public func describe(inputs: [Int]) -> String {
        guard inputs.count == 1 else { return "Inputs \(inputs.map { "\($0 + 1)" }.joined(separator: " + ")), stereo" }
        let kind = inputKind(inputs[0])
        return channelName(inputs[0], input: true) + (kind == .unknown ? "" : " (\(kind.title))")
    }

    public func setRecordInputs(_ inputs: [Int]) {
        guard inputs != recordInputs, recordChoices.contains(inputs), !reopening, notRecording(),
            let deviceUID
        else { return }
        recordInputs = inputs
        var saved = settings.dictionary(forKey: Self.recordInputsKey) as? [String: [Int]] ?? [:]
        saved[deviceUID] = inputs
        settings.set(saved, forKey: Self.recordInputsKey)
        // The engine is told what to record when it opens the interface.
        if state == .open { reopen(keeping: Kept(heard: heard, transport: transport)) }
    }

    /// Says to stop first if a take is on its way.
    func notRecording() -> Bool {
        if recording != .off {
            say("Stop recording first.")
        } else if keeping {
            say("Still keeping what you played. Try again in a moment.")
        }
        return recording == .off && !keeping
    }

    /// Whether a part has something to play notes with, so that Record could take
    /// those.
    public func canTakeNotes(_ part: BandPart) -> Bool {
        part.isForKeys || song?.parts.first { $0.id == part.id }?.instrument != nil
    }

    private func takesNotes(_ part: BandPart) -> Bool { canTakeNotes(part) && !soundParts.contains(part.id) }

    /// Whether Record takes the notes you play on the selected part, or what is
    /// on its way does, and not the sound of an input.
    public var recordsNotes: Bool { take?.notes ?? takesNotes(part) }

    /// For a part that can take notes: whether Record does, or takes sound, as
    /// of a piano in the room.
    public func setRecordsNotes(_ on: Bool) {
        if on { soundParts.remove(part.id) } else { soundParts.insert(part.id) }
    }

    private func notesName(_ part: BandPart) -> String { "Notes on \(part.shortName)" }

    private func nextTakeName(for part: BandPart) -> String {
        // The engine takes no longer names.
        let part = part.name.utf8.count > 100 ? "Take" : part.name
        let used = Set(song?.takes.map(\.name) ?? [])
        return (1...).lazy.map { "\(part) \($0)" }.first { !used.contains($0) } ?? part
    }

    /// Records on the selected part from the start of the bar the playhead is
    /// in, after counting a bar in; or stops. With bars chosen it records only
    /// those, wherever the playhead is.
    public func recordOrStop() {
        guard recording == .off else { return stopRecording() }
        record(on: part, fromBar: playheadBar, only: stretch)
    }

    /// Whether there is a take to play again, on its way or just made.
    public var canRetake: Bool {
        switch recording {
        case .countIn, .on: true
        case .finishing: false
        case .off: lastTakeInUse != nil
        }
    }

    /// Plays the same bars again: ends a take that is on its way, sets the last
    /// one aside and records from where it started. Without one on the selected
    /// part, only records.
    public func retake() {
        if take != nil {
            take?.again = true
            return stopRecording()
        }
        guard let last = lastTakeInUse else { return recordOrStop() }
        record(again: last)
    }

    /// The last take, while it is on the selected part and heard once, and is
    /// what Record would make again.
    private var lastTakeInUse: LastTake? {
        guard let lastTake, lastTake.part == part.id, lastTake.stretch == stretch,
            (lastTake.notes != nil) == takesNotes(part),
            lastTake.notes != nil || stretch == nil || lastTake.repeats == repeats, isInUse(lastTake)
        else { return nil }
        return lastTake
    }

    private func isInUse(_ last: LastTake) -> Bool {
        guard let notes = last.notes else { return clip(of: last) != nil }
        let there = Set((song?.noteClips ?? []).map(\.id))
        return !notes.isEmpty && notes.allSatisfy(there.contains)
    }

    private func clip(of last: LastTake) -> UInt64? {
        guard let song, let take = song.takes.last(where: { $0.name == last.heard }) else { return nil }
        let clips = song.clips.filter { $0.take == take.id }
        return clips.count == 1 ? clips[0].id : nil
    }

    private func record(again last: LastTake) {
        guard let part = parts.first(where: { $0.id == last.part }) else { return }
        // A new one for the same bars takes its place there by itself.
        record(
            on: part, fromBar: last.bar, again: true, insteadOf: last.stretch == nil ? last : nil,
            only: last.stretch)
    }

    /// Goes back to `bar` if it is recorded `again`, and sets the take `insteadOf`
    /// aside once nothing stands in the way. With `only` some bars, plays from
    /// before them until after them.
    private func record(
        on part: BandPart, fromBar bar: Int, again: Bool = false, insteadOf last: LastTake? = nil,
        only stretch: ClosedRange<Int>? = nil
    ) {
        let bar = stretch.map { max(1, $0.lowerBound - runUp) } ?? bar
        guard notRecording() else { return }
        guard let engine, let file, let song else {
            return say("Open a song first, so that the take has somewhere to go.")
        }
        guard !reopening else { return say("Still connecting to the interface. Try again in a moment.") }
        if state == .faulted(.unplugged) { return say("Can't record: the interface is unplugged.") }
        guard isReady else { return say("Can't record: Tonewood isn't connected to your audio interface.") }
        let notes = takesNotes(part)
        if hasNoInputs, !notes {
            return say(
                "Can't record: \(device?.name ?? "this") has no microphone. Choose one under Set Up Inputs and Outputs.")
        }
        guard notes || recordInputs.allSatisfy({ $0 < device?.inputs ?? 0 }) else {
            return say("Can't record: this interface doesn't have the input you chose. Choose another.")
        }
        guard notes || mayRecord() else {
            return say(
                "Can't record: macOS doesn't let Tonewood use the microphone. Turn it on in System Settings, under Privacy & Security.")
        }
        guard !waitingForDisk else { return say(Self.stillWaiting) }
        if case .failed = saveState { return say("Can't record: your latest changes aren't saved yet.") }
        if !notes, let openRate, let rate = song.sampleRates.first(where: { $0 != openRate }) {
            // Takes are chosen between and cut together only at one rate.
            return say(
                "Can't record: this song's recordings were made at \(Double(rate) / 1000) kHz, and \(device?.name ?? "the interface") runs at \(Double(openRate) / 1000) kHz. You can still play it.")
        }
        let name = notes ? notesName(part) : nextTakeName(for: part)
        let path: String
        switch notes ? .success(UUID().uuidString) : file.takePath(named: name) {
        case .success(let free): path = free
        case .failure(let problem): return say("Can't record: \(problem.text)")
        }
        let aside = last.flatMap(clip(of:))
        if let old = last?.notes, !change({ $0.edit(.removeNotes(old, from: part)) }) { return }
        if let last, let aside, !change({ $0.edit(.setAside(clip: aside, take: last.name)) }) { return }
        engine.stop()
        if again || stretch != nil { go(toBar: bar) }
        take = Take(
            name: name, path: path, notes: notes, part: part.id, bar: bar, file: file, lostBefore: lostFrames,
            stretch: stretch, repeats: stretch != nil && repeats && !notes)
        repeated = nil
        if let stretch {
            let frames = frame(ofBar: stretch.lowerBound - 1)..<frame(ofBar: stretch.upperBound)
            take?.punch = (frames, frame(ofBar: stretch.upperBound + runUp))
            punching = .before
            if repeats, !notes { repeated = frames }
        }
        let given: Engine.Completion = { [weak self] outcome in
            MainActor.assumeIsolated { self?.report(outcome, "The click can't follow this song.") }
        }
        if notes {
            // What is there gives way as far as this is played.
            let all = frame(ofBar: bar - 1)..<UInt64.max
            engine.setSong(
                file, withoutNotesOf: part.id, in: take?.punch?.frames ?? all, sampleRate: transport.sampleRate,
                done: given)
        } else if let frames = take?.punch?.frames {
            engine.setSong(
                file, without: part.id, in: frames, repeats: repeats, sampleRate: transport.sampleRate, done: given)
        }
        recording = .countIn(0)
        palette = nil
        showsSongSettings = false
        lens = .track
        message = nil
        if let last, aside != nil { say("\(last.name) is set aside, not deleted.") }
        if last?.notes != nil { say("Your last notes are taken out. Undo brings them back.") }
        if notes, stretch != nil, repeats { say("Notes are recorded once through: repeating is only for sound so far.") }
        // A bar, or two where one is too short to feel the tempo.
        let beats = file.beatsInBars(from: bar - 1, count: 1)?.first ?? Meter.beatsPerBar
        // The bars before a punch do the same.
        let runsUp = stretch.map { $0.lowerBound > bar } ?? false
        let countIn = runsUp ? 0 : beats < 3 ? 2 * beats : min(beats, 32)
        if notes {
            return engine.startNotes(countIn: countIn) { [weak self] outcome in
                MainActor.assumeIsolated {
                    guard let self, let take = self.take, take.path == path, !take.stopped else { return }
                    if outcome.isOK { self.recording = .on } else { self.takeRefused(outcome) }
                }
            }
        }
        engine.arm(path) { [weak self] outcome in
            MainActor.assumeIsolated {
                guard let self, let take = self.take, take.path == path, !take.stopped else { return }
                guard outcome.isOK else { return self.takeRefused(outcome) }
                self.engine?.startTake(countIn: countIn) { [weak self] outcome in
                    MainActor.assumeIsolated {
                        guard let self, let take = self.take, take.path == path, !take.stopped else { return }
                        if outcome.isOK { self.recording = .on } else { self.takeRefused(outcome) }
                    }
                }
            }
        }
    }

    /// The take did not start, so there is nothing of it.
    private func takeRefused(_ outcome: Engine.Outcome) {
        engine?.disarm()
        switch outcome.code {
        case TONEWOOD_CODE_NOT_MUTED:
            say("Can't record yet: the speakers are still on, and the mic would hear them. Try again in a moment.")
        case TONEWOOD_CODE_FAULTED, TONEWOOD_CODE_NOT_OPEN:
            say("The interface stopped, so nothing was recorded.")
        case TONEWOOD_CODE_FILE_ERROR:
            say("Can't record: \(Self.whyNotWritten(outcome.text)).")
        default:
            say("The take did not start, so nothing was recorded. \(outcome.text)")
        }
        takeIsOver()
    }

    private static func whyNotWritten(_ text: String) -> String {
        text.contains("os error 28") ? "the disk is full" : "the disk could not be written to (\(text))"
    }

    /// Stops by itself once the bars after a punch are over, unless it repeats.
    private func followPunch(at time: UInt64) {
        guard let take, let punch = take.punch else { return set(\.punching, nil) }
        guard recording == .on else { return }
        let frame = transport.frame(at: time)
        if take.repeats {
            let into = frame - Double(punch.frames.lowerBound)
            set(\.punching, into < 0 ? .before : .inside)
            return set(\.pass, into < 0 ? nil : Int(into / Double(punch.frames.count)) + 1)
        }
        set(\.punching, frame < Double(punch.frames.lowerBound) ? .before
            : frame < Double(punch.frames.upperBound) ? .inside : .after)
        if frame >= Double(punch.stop) { stopRecording() }
    }

    /// What to do in the bars around those that are recorded for.
    public var punchTitle: String? {
        guard recording == .on else { return nil }
        return switch punching {
        case .before: "Play along"
        case .after: "Play on"
        case .inside, nil: nil
        }
    }

    /// What to show while recording.
    public var liveTitle: String { "● Recording" + (pass.map { ", pass \($0)" } ?? "") }

    /// Whether what is played now is what is being recorded for.
    public var isLive: Bool { recording == .on && (punching == nil || punching == .inside) }

    private func stopRecording() {
        guard let engine, take?.stopped == false else { return }
        take?.stopped = true
        recording = .finishing
        if take?.notes == true {
            // First, as the keys still down are held until the end.
            engine.endNotes { [weak self] outcome in
                MainActor.assumeIsolated { self?.notesEnded(outcome) }
            }
            return engine.stop()
        }
        // `takeEnded` has been told by the time this is answered.
        engine.punchOut { [weak self] outcome in
            MainActor.assumeIsolated {
                guard let self, self.take != nil, !self.waitingForDisk else { return }
                if outcome.isOK ? outcome.frames == 0 : outcome.code == TONEWOOD_CODE_NOT_ARMED {
                    self.say("Count-in cancelled. Nothing was recorded.")
                    self.takeIsOver(mayGoAgain: true)
                } else if !outcome.isOK, outcome.code != TONEWOOD_CODE_TIMEOUT {
                    self.takeRefused(outcome)
                }
            }
        }
        engine.stop()
        engine.disarm()
    }

    /// Puts the notes that were played into the song.
    private func notesEnded(_ outcome: Engine.Outcome) {
        guard let take, take.notes, !waitingForDisk else { return }
        recording = .finishing
        let played = outcome.played
        guard outcome.isOK, let engine else {
            say("The interface stopped, so nothing was recorded.")
            return takeIsOver()
        }
        guard played.frames > 0, let start = played.position, let part = parts.first(where: { $0.id == take.part })
        else {
            say("Count-in cancelled. Nothing was recorded.")
            return takeIsOver(mayGoAgain: true)
        }
        let (latency, file) = (latency, take.file)
        let before = Set((song?.noteClips ?? []).map(\.id))
        let stretch = take.punch?.frames ?? start..<UInt64.max
        waitForDisk {
            file.addNotes(played, from: engine, to: part, latency: latency, in: stretch)
        } then: { model, problem in
            model.refreshSong()
            let bars = take.stretch.map { " in \(Self.name(of: $0))" } ?? ""
            let again = model.take?.again == true
            if let problem, problem.code == TONEWOOD_SONG_REFUSED {
                if !again { model.say("You played no notes\(bars), so the song has not changed.") }
            } else if let problem {
                model.songNotice = Notice(
                    title: "Your notes are not in the song.",
                    detail: "\(problem.text.prefix(1).uppercased())\(problem.text.dropFirst()).", fix: .dismiss)
            } else {
                // Pieces that were cut off are new too, but it is added last.
                let new = (model.song?.noteClips ?? []).filter { !before.contains($0.id) && $0.part == part.id }
                model.lastTake = LastTake(
                    name: take.name, part: part.id, bar: take.bar, stretch: take.stretch, heard: take.name,
                    path: take.path, notes: new.map(\.id).max().map { [$0] })
                if take.interrupted {
                    model.songNotice = Notice(
                        title: "Your notes end early, because the interface stopped.",
                        detail: "What you played up to then is in the song.", fix: .dismiss)
                } else if !again {
                    model.say("Your notes are on \(part.name)\(bars). Play to hear them, or undo to take them out.")
                }
            }
            model.engine?.locate(start)
            model.takeIsOver(mayGoAgain: !take.interrupted)
        }
    }

    /// The take's file is complete, or as complete as it will be: puts it into
    /// the song.
    private func takeEnded(_ report: TakeReport) {
        guard let take, !waitingForDisk else { return }
        recording = .finishing
        if !take.stopped {
            engine?.stop()
            engine?.disarm()
        }
        let (latency, lost) = (latency, lostFrames > take.lostBefore)
        waitForDisk {
            guard let punch = take.punch else {
                return take.file.addTake(at: take.path, to: take.part, name: take.name, latency: latency)
            }
            let add = take.repeats ? take.file.addLooped : take.file.addPunched
            return add(take.path, take.part, take.name, latency, punch.frames)
        } then: { model, problem in
            let song = model.refreshSong()?.song
            let isThere = song?.takes.contains { $0.name == take.name } ?? false
            let passes = song?.takes.filter { $0.name == take.name || $0.name.hasPrefix("\(take.name), pass ") } ?? []
            if isThere {
                let used = Set(song?.clips.map(\.take) ?? [])
                model.lastTake = LastTake(
                    name: take.name, part: take.part, bar: take.bar, stretch: take.stretch, repeats: take.repeats,
                    heard: passes.last { used.contains($0.id) }?.name ?? take.name, path: take.path)
            }
            // Stopped before the bars it was for.
            let early = !isThere && take.stopped && report.problem == nil && take.stretch != nil
                && problem?.code == TONEWOOD_SONG_REFUSED
            // If something went wrong, the user should hear of it first.
            let mayGoAgain = early || isThere && report.problem == nil && take.stopped
            let again = mayGoAgain && model.take?.again == true
            if early {
                if !again { model.say("Stopped before \(Self.name(of: take.stretch!)), so the song has not changed.") }
            } else if !isThere {
                let file = URL(fileURLWithPath: take.path)
                let kept = FileManager.default.fileExists(atPath: take.path)
                let why = problem?.text ?? report.problem ?? "it could not be added"
                model.songNotice = Notice(
                    title: "\(take.name) is not in the song.",
                    detail: "\(why.prefix(1).uppercased())\(why.dropFirst())."
                        + (kept ? " What was recorded is in the song's folder, in \(file.lastPathComponent)." : ""),
                    fix: .dismiss)
            } else if let why = report.problem {
                model.songNotice = Notice(
                    title: "\(take.name) ended early: \(Self.whyNotWritten(why)).",
                    detail: "What was recorded up to then is in the song.", fix: .dismiss)
            } else if !take.stopped {
                model.songNotice = Notice(
                    title: "\(take.name) ended early, because the interface stopped.",
                    detail: "What was recorded up to then is in the song.", fix: .dismiss)
            } else if again {
                // It is about to be set aside.
            } else if lost {
                model.songNotice = Notice(
                    title: "\(take.name) has gaps in it.",
                    detail: "The disk could not keep up. Listen to it before you keep it.", fix: .dismiss)
            } else if let stretch = take.stretch, passes.count > 1, let heard = model.lastTake?.heard {
                model.say(
                    "\(passes.count) passes of \(Self.name(of: stretch)) are takes now. You hear \(heard). Choose another in Sculpt.")
            } else if let stretch = take.stretch {
                model.say("\(take.name) is in \(Self.name(of: stretch)). Play to hear it, or undo to take it out.")
            } else {
                model.say("\(take.name) is in the song. Play to hear it, or undo to take it out.")
            }
            // Back to where it starts, to hear it.
            if let start = report.start { model.engine?.locate(start) }
            model.takeIsOver(mayGoAgain: mayGoAgain)
        }
    }

    private func takeIsOver(mayGoAgain: Bool = false) {
        let ended = take
        take = nil
        recording = .off
        punching = nil
        pass = nil
        // It played without what was to be replaced.
        if let ended, ended.punch != nil || ended.notes { giveSong(ended.file) }
        // Such as quitting.
        if let next = afterTake {
            afterTake = nil
            return next()
        }
        guard mayGoAgain, let ended, ended.again else { return }
        if let lastTake, lastTake.path == ended.path { return record(again: lastTake) }
        // It was only counted in.
        if let part = parts.first(where: { $0.id == ended.part }) {
            record(on: part, fromBar: ended.bar, again: true, only: ended.stretch)
        }
    }

    // MARK: Keeping what was played without recording

    /// The part for notes played on a keyboard: the selected one if it is for
    /// that, or else the first that is.
    var partForNotes: BandPart.ID {
        let playing = Set((song?.parts ?? []).filter { $0.instrument != nil }.map(\.id))
        if playing.contains(part.id) || part.isForKeys { return part.id }
        return (parts.first { playing.contains($0.id) } ?? parts.first(where: \.isForKeys) ?? part).id
    }

    /// Puts what was just played on the selected part, though nothing was
    /// recorded, and notes from a keyboard on the part for them: where it was
    /// played, if that was along with the song, or else at the start of the bar
    /// the playhead is in.
    public func keepWhatIPlayed() {
        guard notRecording() else { return }
        guard let engine, let file, let song else {
            return say("Open a song first, so that what you played has somewhere to go.")
        }
        guard !waitingForDisk else { return say(Self.stillWaiting) }
        guard hasNoInputs || mayRecord() else {
            return say(
                "Nothing was kept: macOS doesn't let Tonewood use the microphone. Turn it on in System Settings, under Privacy & Security.")
        }
        if case .failed = saveState { return say("Nothing was kept: your latest changes aren't saved yet.") }
        let rate = UInt32(transport.sampleRate)
        if let other = song.sampleRates.first(where: { $0 != rate }) {
            return say(
                "Can't keep it: this song's recordings were made at \(Double(other) / 1000) kHz, and the interface runs at \(Double(rate) / 1000) kHz.")
        }
        let (name, part, notesPart) = (nextTakeName(for: part), part.id, partForNotes)
        let path: String
        switch file.takePath(named: name) {
        case .success(let free): path = free
        case .failure(let problem): return say("Can't keep it: \(problem.text)")
        }
        let (bar, latency) = (frame(ofBar: playheadBar - 1), UInt64(latency))
        keeping = true
        engine.keepPlayed(path) { [weak self] outcome in
            MainActor.assumeIsolated {
                guard let self else { return }
                guard outcome.isOK else { return self.nothingKept(outcome) }
                var played = outcome.played
                if played.position != nil {
                    // It was played to what was heard, which is this much late.
                    let late = min(latency, played.frames)
                    played.first += late
                    played.frames -= late
                }
                let (kept, start) = (played, played.position ?? bar)
                let sounded = !outcome.text.isEmpty
                // The sound of a keyboard and its notes on one part would be
                // heard twice.
                let once = sounded && notesPart == part
                let notes = once ? nil : (from: engine, part: notesPart)
                // Then the notes are what counts, whatever a mic heard of them.
                let onlyNotes = once && self.recordsNotes
                let before = Set(self.layout.noteClips.map(\.id))
                self.waitForDisk {
                    if onlyNotes,
                        file.addPlayed(
                            kept, at: nil, to: part, notes: (from: engine, part: part), name: name, start: start) == nil
                    {
                        // Written for this only, a moment ago.
                        try? FileManager.default.removeItem(atPath: path)
                        return (problem: SongFile.Problem?.none, sounded: false)
                    }
                    return (
                        problem: file.addPlayed(
                            kept, at: sounded ? path : nil, to: part, notes: notes, name: name, start: start),
                        sounded: sounded
                    )
                } then: { model, result in
                    let (problem, sounded) = result
                    model.refreshSong()
                    if let problem {
                        model.songNotice = Notice(
                            title: "What you played is not in the song.",
                            detail: "\(problem.text.prefix(1).uppercased())\(problem.text.dropFirst())."
                                + (sounded
                                    ? " It is in the song's folder, in \(URL(fileURLWithPath: path).lastPathComponent)."
                                    : " You can try again for two minutes."),
                            fix: .dismiss)
                    } else {
                        let place = file.place(atFrame: Double(start), sampleRate: Double(rate))
                        let bar = place.map { " at bar \($0.position.bar)" } ?? ""
                        let added = model.layout.noteClips.contains { !before.contains($0.id) }
                        let onPart = model.parts.first { $0.id == notesPart }?.name ?? ""
                        let what =
                            !sounded
                            ? "the notes you just played on \(onPart)"
                            : "what you just played as \(name)\(added ? ", and its notes on \(onPart)," : "")"
                        model.say(
                            "Kept \(what)\(bar)\(kept.position == nil ? "" : ", where you played \(sounded ? "it" : "them")"). Undo takes \(sounded ? "it" : "them") out.")
                    }
                    model.keepingIsOver()
                }
            }
        }
    }

    private func nothingKept(_ outcome: Engine.Outcome) {
        switch outcome.code {
        case TONEWOOD_CODE_NOTHING_PLAYED where hasNoInputs:
            say("Nothing to keep: no notes were played in the last two minutes.")
        case TONEWOOD_CODE_NOTHING_PLAYED:
            say(
                "Nothing to keep: \(describe(inputs: recordInputs)) was silent for the last two minutes, and no notes were played.")
        case TONEWOOD_CODE_NOT_OPEN:
            say("Nothing to keep: Tonewood isn't connected to your audio interface.")
        case TONEWOOD_CODE_NO_CAPTURE_INPUTS:
            say("Nothing to keep: this interface doesn't have the input you chose. Choose another.")
        case TONEWOOD_CODE_FILE_ERROR:
            say("Not kept: \(Self.whyNotWritten(outcome.text)). You can try again for two minutes.")
        default:
            say("Not kept. \(outcome.text)")
        }
        keepingIsOver()
    }

    private func keepingIsOver() {
        keeping = false
        let next = afterTake
        afterTake = nil
        next?()
    }

    // MARK: A MIDI keyboard's buttons and knobs

    /// Gives `target` the next button that is pressed or knob that is turned.
    public func learn(_ target: ControlTarget) {
        learning = target
        learningLeft = 20
        guard isReady else {
            learning = nil
            return say("Set up your inputs and outputs first. Your keyboard is heard once they are on.")
        }
        say(
            target.isKnob
                ? "Now turn the knob for \(target.title.lowercased())."
                : "Now press the button for \(target.title.lowercased()).")
    }

    public func stopLearning() { learning = nil }

    public func forgetControl(_ target: ControlTarget) {
        controls.forget(target)
        settings.set(controls.saved, forKey: Self.controlsKey)
    }

    private func moved(_ id: ControlID, to value: Int) {
        if let target = learning {
            // Letting go of a button is not pressing it.
            guard target.isKnob || value > 0 else { return }
            learning = nil
            controls.learn(target, from: id)
            settings.set(controls.saved, forKey: Self.controlsKey)
            return say("Done: control \(id.number) on \(id.keyboard) is now \(target.title.lowercased()).")
        }
        guard let target = controls.target(of: id), target.isKnob || value > 0 else { return }
        // Trying them out while setting up changes nothing.
        if settingUp { return say("That one is: \(target.title.lowercased()).") }
        if target.isKnob { turned(id, target, to: Double(value) / 127) } else { pressed(target) }
    }

    private func pressed(_ target: ControlTarget) {
        switch target {
        case .play: if recording == .off, !playing { playOrStop() }
        case .stop: if recording != .off || playing { playOrStop() } else { goToStart() }
        case .record: recordOrStop()
        case .retake: retake()
        case .loop: run(.repeatBars)
        case .back:
            if recording != .off { retake() } else if sections.isEmpty { goToStart() } else { goToPreviousSection() }
        case .forward: goToNextSection()
        case .level, .body, .detail, .glue, .tape, .vocalRoom, .kickRoom, .balance: break
        }
    }

    /// What a knob turns: its name, how it reads, where it is, and how far it
    /// goes in which steps.
    private func knob(
        for target: ControlTarget
    ) -> (name: String, text: String, value: Double, range: ClosedRange<Double>, step: Double)? {
        if target == .balance {
            return ("Me or the band", "\(Int((balance * 100).rounded()))% me", balance, 0...1, 0.01)
        }
        if target == .level {
            return ("\(part.name) level", part.levelText, part.level, BandPart.levels, BandPart.levelStep)
        }
        guard let control = tone.first(where: { $0.id == target.goal }) else { return nil }
        return ("\(part.name) \(control.name.lowercased())", control.text, control.value, control.range, control.step)
    }

    /// Takes a knob from 0 to 1.
    private func turned(_ id: ControlID, _ target: ControlTarget, to place: Double) {
        if target != .balance {
            guard song != nil else { return say("Open a song first.") }
            guard notRecording() else { return }
        }
        guard let knob = knob(for: target) else { return say("\(part.name) has nothing for that knob.") }
        let (low, length) = (knob.range.lowerBound, knob.range.upperBound - knob.range.lowerBound)
        // Songs can hold values that no slider reaches.
        let current = min(max((knob.value - low) / length, 0), 1)
        let what = target == .balance ? "" : "\(part.id) \(target.rawValue)"
        guard pickups[id, default: Pickup()].takes(what, at: current, place: place) else {
            return say("\(knob.name) is at \(knob.text). Turn the knob \(place < current ? "up" : "down") to take hold of it.")
        }
        let new = ((low + place * length) / knob.step).rounded() * knob.step
        if new != knob.value {
            message = nil
            switch target {
            case .balance: setBalance(new)
            case .level: moveLevel(of: part, to: new)
            default: if let goal = target.goal { moveTone(goal, to: new) }
            }
        }
        guard let now = self.knob(for: target) else { return }
        pickups[id]?.gave(what, min(max((now.value - low) / length, 0), 1))
        // Unless it has been said why it did not change.
        if message == nil { say("\(now.name): \(now.text)") }
    }

    // MARK: Keys and commands

    public func go(to lens: Lens) {
        palette = nil
        self.lens = lens
    }

    public func togglePalette() {
        guard !settingUp else { return }
        palette = palette == nil
            ? Palette(
                parts: parts, sections: sections, arrangements: arrangements.count, lanes: lanes(of: part)) : nil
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
            case .space, .record, .retake: return false
            }
            return true
        }
        // These always do the same, except while typing.
        guard !typing, !settingUp else { return false }
        switch key {
        case .space: if !repeated { playOrStop() }
        case .record: if !repeated { recordOrStop() }
        case .retake: if !repeated { retake() }
        case .escape where shaping != nil: giveUp()
        case .escape where stretch != nil && recording == .off: forgetBars()
        case .escape where typedKeys != nil: toggleTypedKeys()
        default: return false
        }
        return true
    }

    public func run(_ command: Command) { run(command.action) }

    public func run(_ action: Command.Action) {
        palette = nil
        switch action {
        case .newSong: ask?(.newSong)
        case .openSong: ask?(.openSong)
        case .songSettings:
            if song == nil { say("Open a song first.") } else { showsSongSettings = true }
        case .undo: undo()
        case .redo: redo()
        case .go(let lens): go(to: lens)
        case .playOrStop: playOrStop()
        case .record: recordOrStop()
        case .retake: retake()
        case .keepPlayed: keepWhatIPlayed()
        case .typedKeys: toggleTypedKeys()
        case .toStart: goToStart()
        case .section(let id): sections.first { $0.id == id }.map { go(to: $0) }
        case .choose(let id):
            guard let section = sections.first(where: { $0.id == id }) else { return }
            choose(bars: section.firstBar, to: section.firstBar + section.bars - 1)
            say("Record now replaces only \(section.name). Press R when you are ready.")
        case .forgetBars:
            if stretch == nil { say("No bars are chosen.") } else { forgetBars() }
        case .repeatBars:
            guard notRecording() else { return }
            guard let bars = stretchName else {
                return say("Choose some bars first: drag across them on the ruler in Sculpt.")
            }
            setRepeats(!repeats)
            say(repeats ? "Record now repeats \(bars) until you stop. Each pass is a take." : "Record now plays \(bars) once.")
        case .addSection(let kind):
            lens = .write
            add(kind)
        case .duplicateSection(let id): sections.first { $0.id == id }.map(duplicate)
        case .moveSection(let id, let places): sections.first { $0.id == id }.map { move($0, by: places) }
        case .words(let id):
            guard notRecording() else { return }
            lens = .write
            editingWords = id
        case .slow(let id):
            guard let section = sections.first(where: { $0.id == id }) else { return }
            setSlowing(slowing(of: section) == nil ? 2 : nil, of: section)
        case .newArrangement: addArrangement()
        case .nudge(let how): nudge(how)
        case .toLane(let lane): moveRecordingHere(to: lane)
        case .lanes(let id):
            lens = .sculpt
            parts.first { $0.id == id }.map(toggleLanes)
        case .nextArrangement: useNextArrangement()
        case .nextSection: goToNextSection()
        case .previousSection: goToPreviousSection()
        case .showPlayhead:
            lens = .sculpt
            showPlayhead()
        case .reverb: setReverb(!reverb)
        case .announce(let cues): setSectionCues(cues)
        case .setUp: setUp()
        case .setUpKeyboard: setUp(.keyboard)
        case .foldTone:
            lens = .sculpt
            toneFolded.toggle()
        case .foldTakes:
            lens = .sculpt
            if editor == .takes { takesFolded.toggle() } else { (askedEditor, takesFolded) = (.takes, false) }
        case .showInstrument:
            lens = .sculpt
            askedEditor = .instrument
        case .instrument(let change): run(change)
        case .edit(let part):
            selectedPart = part
            lens = .sculpt
        case .mute(let id, let on):
            mix(id, { setMuted(on, $0) }) { "\($0.name) \(on ? "muted" : "unmuted")" }
        case .solo(let id, let on):
            mix(id, { setSolo(on, $0) }) { on ? "Hearing \($0.name) on its own" : "\($0.name) is not solo any more" }
        case .louder(let id): mix(id, { turn($0, up: true) }) { "\($0.name) at \($0.levelText)" }
        case .quieter(let id): mix(id, { turn($0, up: false) }) { "\($0.name) at \($0.levelText)" }
        case .step(let id, let step): mix(id, { move($0, step) }) { "\($0.name): \($0.placeText)" }
        case .room(let room):
            lens = .stage
            setRoom(room)
        case .fadeOut:
            lens = .stage
            toggleFade()
        }
    }

    /// Changes a part and says how it is now, as it may be out of sight.
    private func mix(_ id: BandPart.ID, _ change: (BandPart) -> Void, say text: (BandPart) -> String) {
        guard let part = parts.first(where: { $0.id == id }) else { return }
        message = nil
        change(part)
        // Unless it has already been said why nothing changed.
        if message == nil, let now = parts.first(where: { $0.id == id }) { say(text(now)) }
    }

    private func report(_ outcome: Engine.Outcome, _ problem: String) {
        if !outcome.isOK { say("\(problem) \(outcome.text)") }
    }

    func tell(_ text: String) { say(text) }

    private func say(_ text: String) {
        message = text.trimmingCharacters(in: .whitespaces)
        messageLeft = 6
    }
}
