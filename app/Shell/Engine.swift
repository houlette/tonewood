import Foundation
import Tonewood

/// The Rust audio engine. It has its own control and audio threads; the calls
/// here only queue requests and copy out what it published. Use it from one
/// thread.
public final class Engine {
    /// The simulated device's identifier.
    public static let simulatedUID = TONEWOOD_SIMULATED_UID

    /// What became of a request.
    public struct Outcome: Equatable {
        public var code: Int32
        public var text: String
        /// Frames in the take that `punchOut` ended.
        public var frames: UInt64 = 0
        /// What `keepPlayed` found.
        public var played = Played()
        public var isOK: Bool { code == TONEWOOD_CODE_OK }
    }

    public typealias Completion = (Outcome) -> Void

    let bridge: OpaquePointer
    private var waiting: [UInt64: Completion] = [:]

    /// Told by `poll` when a song's recordings are ready to play, or can't be:
    /// for each device opened and each `setSong`, and if one fails later.
    public var onSong: ((SongReport) -> Void)?
    /// Told by `poll` when a take's file is complete, or could not be written to
    /// the end; before the answer to the `punchOut` that ended it.
    public var onTake: ((TakeReport) -> Void)?

    /// Told by `poll` that a control of a MIDI keyboard moved, to 0 up to 127.
    public var onControl: ((ControlID, Int) -> Void)?

    /// Fails if the engine cannot start, or was built from other sources than
    /// its header.
    public init?(simulated: Bool = false, loopback: Bool = false) {
        guard tonewood_abi_version() == UInt32(TONEWOOD_ABI_VERSION) else { return nil }
        var flags: UInt32 = 0
        if simulated { flags |= UInt32(TONEWOOD_CREATE_SIMULATED) }
        if loopback { flags |= UInt32(TONEWOOD_CREATE_SIMULATED_LOOPBACK) }
        guard let bridge = tonewood_bridge_create(flags) else { return nil }
        self.bridge = bridge
    }

    /// Stops audio. Waits for a device that is still opening.
    deinit {
        tonewood_bridge_destroy(bridge)
    }

    /// The clock of `Transport.hostTime`.
    public static var hostTime: UInt64 { tonewood_host_time_ns() }

    // MARK: Reading

    /// Nil if nothing consistent could be read this time. Levels are the peaks
    /// since the last call, so only one place may call this.
    public func status() -> EngineStatus? {
        var raw = TonewoodStatus()
        guard tonewood_status(bridge, &raw) == TONEWOOD_OK else { return nil }
        return EngineStatus(raw)
    }

    /// Answers finished requests and returns whether the device or label lists
    /// may have changed.
    public func poll() -> Bool {
        var event = TonewoodEvent()
        var listsChanged = false
        while tonewood_poll_event(bridge, &event) == 1 {
            switch event.kind {
            case UInt32(TONEWOOD_EVENT_RESULT):
                var outcome = Outcome(code: event.code, text: string(event.text), frames: event.value0)
                outcome.played = Played(
                    first: event.value0, frames: event.value1,
                    // TONEWOOD_NO_POSITION, which Swift can't see on every system.
                    position: event.value2 == .max ? nil : event.value2)
                waiting.removeValue(forKey: event.request_id)?(outcome)
            case UInt32(TONEWOOD_EVENT_SONG):
                onSong?(
                    SongReport(
                        code: event.code, silent: Int(event.value0), missing: Int(event.value1),
                        libraries: Int(event.value2), text: string(event.text)))
            case UInt32(TONEWOOD_EVENT_TAKE_FINISHED):
                onTake?(TakeReport(start: event.value1))
            case UInt32(TONEWOOD_EVENT_TAKE_ERROR):
                onTake?(TakeReport(problem: string(event.text)))
            case UInt32(TONEWOOD_EVENT_CONTROL):
                let id = ControlID(
                    keyboard: string(event.text), channel: Int(event.value0 / 256) + 1, number: Int(event.value0 % 256))
                onControl?(id, Int(event.value1))
            case UInt32(TONEWOOD_EVENT_DEVICES_CHANGED):
                listsChanged = true
            default:
                break
            }
        }
        return listsChanged
    }

    public func devices() -> [AudioDevice] {
        list { bridge, generation, index, out in
            tonewood_device_at(bridge, generation, index, out)
        } count: {
            $0.device_count
        } empty: {
            TonewoodDevice()
        }.map(AudioDevice.init)
    }

    /// The labels of every device.
    public func labels() -> [ChannelLabel] {
        list { bridge, generation, index, out in
            tonewood_alias_at(bridge, generation, index, out)
        } count: {
            $0.alias_count
        } empty: {
            TonewoodAlias()
        }.compactMap(ChannelLabel.init)
    }

    /// Reads a whole list at one generation, trying again if it changes
    /// meanwhile.
    private func list<Item>(
        at read: (OpaquePointer, UInt64, UInt32, UnsafeMutablePointer<Item>) -> Int32,
        count: (TonewoodSnapshot) -> UInt32,
        empty: () -> Item
    ) -> [Item] {
        for _ in 0..<10 {
            var snapshot = TonewoodSnapshot()
            guard tonewood_snapshot(bridge, &snapshot) == TONEWOOD_OK else { continue }
            let total = count(snapshot)
            var items: [Item] = []
            for index in 0..<total {
                var item = empty()
                guard read(bridge, snapshot.generation, index, &item) == TONEWOOD_OK else { break }
                items.append(item)
            }
            if items.count == Int(total) { return items }
        }
        return []
    }

    /// Plays MIDI on the open device at once, as one more keyboard does.
    @discardableResult func playMIDI(_ bytes: [UInt8]) -> Bool {
        tonewood_play_midi(bridge, bytes, UInt32(bytes.count)) == TONEWOOD_OK
    }

    /// As if the simulated device's keyboard sent MIDI.
    @discardableResult func simulateMIDI(_ bytes: [UInt8]) -> Bool {
        tonewood_simulate_midi(bridge, bytes, UInt32(bytes.count)) == TONEWOOD_OK
    }

    // MARK: Requests

    /// Whether `poll` has answered all that was asked.
    var hasAnswered: Bool { waiting.isEmpty }

    /// Calls `done` from `poll` once the engine has answered `request`, or at
    /// once if it was not accepted.
    private func expect(_ request: UInt64, _ done: Completion?) {
        guard request != 0 else {
            done?(Outcome(code: TONEWOOD_CODE_BUSY, text: "The audio engine is busy"))
            return
        }
        waiting[request] = done
    }

    /// `recording` are the inputs, from 0, that a take will hold.
    public func open(_ device: AudioDevice, rate: UInt32, recording: [Int], done: Completion? = nil) {
        expect(
            tonewood_open_device(
                bridge, device.uid, rate, device.preferredBuffer, recording.map(UInt32.init),
                UInt32(recording.count)),
            done)
    }

    /// Makes ready to record into the new file `path`, which silences the
    /// speakers if a mic is recorded.
    public func arm(_ path: String, done: Completion? = nil) { expect(tonewood_arm(bridge, path), done) }

    /// Starts the transport and the armed take together, after `countIn` beats
    /// that lead up to the start of the bar the playhead is in. `done` is called
    /// once the take runs.
    public func startTake(countIn: Int, done: Completion? = nil) {
        expect(tonewood_start_take(bridge, UInt32(countIn)), done)
    }

    /// As `startTake`, to record what is played on keyboards and not an input:
    /// nothing is armed and there is no file.
    public func startNotes(countIn: Int, done: Completion? = nil) {
        expect(tonewood_start_notes(bridge, UInt32(countIn)), done)
    }

    /// Ends that, or calls its count-in off; then no frames were `played`. What
    /// was is for `SongFile.addNotes`.
    public func endNotes(done: Completion? = nil) { expect(tonewood_end_notes(bridge), done) }

    /// Ends the take, or calls its count-in off.
    public func punchOut(done: Completion? = nil) { expect(tonewood_punch_out(bridge), done) }
    public func disarm(done: Completion? = nil) { expect(tonewood_disarm(bridge), done) }

    /// Writes the last two minutes of the inputs that a take records to the new
    /// file `path`, though nothing was recorded, and finds what was just played
    /// in them or on a MIDI keyboard. The answer's text is empty if there was no
    /// sound: then there is no file.
    public func keepPlayed(_ path: String, done: Completion? = nil) {
        expect(tonewood_keep_played(bridge, path), done)
    }

    public func close(done: Completion? = nil) { expect(tonewood_close_device(bridge), done) }
    public func play(done: Completion? = nil) { expect(tonewood_play(bridge), done) }
    public func stop(done: Completion? = nil) { expect(tonewood_stop(bridge), done) }

    public func locate(_ frame: UInt64, done: Completion? = nil) {
        expect(tonewood_locate(bridge, frame), done)
    }

    public func setTempo(_ bpm: Double, done: Completion? = nil) {
        expect(tonewood_set_bpm(bridge, bpm), done)
    }

    /// Plays the song as it is now, recordings and click, or without one the
    /// click at `setTempo`'s tempo. `done` answers for the click, `onSong` for
    /// the recordings.
    public func setSong(_ song: SongFile?, done: Completion? = nil) {
        expect(tonewood_set_song(bridge, song?.handle), done)
    }

    /// As `setSong`, but with nothing of a part's recordings in a stretch of
    /// transport frames: what to play along with while that is recorded anew.
    /// If it `repeats`, it comes round without a gap, and the transport's
    /// frames go on counting past its end.
    public func setSong(
        _ song: SongFile, without part: BandPart.ID, in stretch: Range<UInt64>, repeats: Bool = false,
        sampleRate: Double, done: Completion? = nil
    ) {
        let give = repeats ? tonewood_set_song_looped : tonewood_set_song_without
        expect(
            give(bridge, song.handle, part, UInt32(sampleRate), stretch.lowerBound, stretch.upperBound), done)
    }

    /// As `setSong`, but with none of a part's notes in a stretch of transport
    /// frames, which are being played anew.
    public func setSong(
        _ song: SongFile, withoutNotesOf part: BandPart.ID, in stretch: Range<UInt64>, sampleRate: Double,
        done: Completion? = nil
    ) {
        expect(
            tonewood_set_song_without_notes(
                bridge, song.handle, part, UInt32(sampleRate), stretch.lowerBound, stretch.upperBound),
            done)
    }

    /// Has the MIDI keyboards play this part's instrument in the song given
    /// with `setSong`, or an electric piano `orPiano` if it has none.
    public func setLivePart(_ part: BandPart.ID, orPiano: Bool, done: Completion? = nil) {
        expect(tonewood_set_live_part(bridge, part, orPiano ? 1 : 0), done)
    }

    /// -1 is all "me", 1 all "band".
    public func setTilt(_ tilt: Float, done: Completion? = nil) {
        expect(tonewood_set_tilt(bridge, tilt), done)
    }

    public func setReverb(_ level: Float, done: Completion? = nil) {
        expect(tonewood_set_reverb_level(bridge, level), done)
    }

    /// Announces a song's sections in the headphones.
    public func setSectionCues(_ cues: SectionCues, done: Completion? = nil) {
        let kind =
            switch cues {
            case .none: TONEWOOD_CUES_OFF
            case .chime: TONEWOOD_CUES_CHIME
            case .voice: TONEWOOD_CUES_SPOKEN
            }
        expect(tonewood_set_section_cues(bridge, UInt32(kind)), done)
    }

    /// How a section's name, or "2" and so on for the count, sounds when spoken.
    public func addCueWord(_ text: String, samples: [Float], sampleRate: Double, done: Completion? = nil) {
        expect(
            tonewood_add_cue_word(bridge, text, UInt32(sampleRate), samples, UInt32(samples.count)), done)
    }

    public func setHeard(_ heard: Bool, input: Int, done: Completion? = nil) {
        expect(tonewood_set_monitored(bridge, UInt32(input), heard ? 1 : 0), done)
    }

    public func refreshDevices(done: Completion? = nil) {
        expect(tonewood_refresh_devices(bridge), done)
    }

    public func setLabel(_ label: ChannelLabel, done: Completion? = nil) {
        let channel = UInt32(label.channel)
        switch label.use {
        case .input(let kind):
            expect(
                tonewood_set_input_alias(
                    bridge, label.deviceUID, channel, label.name, kind.rawValue), done)
        case .output(let role):
            expect(
                tonewood_set_output_alias(
                    bridge, label.deviceUID, channel, label.name, role.rawValue), done)
        }
    }

    public func loadLabels(from file: URL, done: Completion? = nil) {
        expect(tonewood_load_aliases(bridge, file.path), done)
    }

    public func saveLabels(to file: URL, done: Completion? = nil) {
        expect(tonewood_save_aliases(bridge, file.path), done)
    }
}

/// The text in a fixed-size, NUL-terminated C array.
func string<Characters>(_ characters: Characters) -> String {
    withUnsafeBytes(of: characters) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
}
