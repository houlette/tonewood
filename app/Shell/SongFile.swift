import Foundation
import Tonewood

/// What the app shows of a song. The field names are `project.json`'s.
public struct Song: Decodable, Equatable {
    public struct Key: Decodable, Equatable {
        public var tonic: String
        public var mode: String
    }

    public struct TimeSignature: Decodable, Hashable, CustomStringConvertible {
        public var beats: Int
        public var unit: Int

        public init(beats: Int, unit: Int) {
            self.beats = beats
            self.unit = unit
        }

        public var description: String { "\(beats)/\(unit)" }
    }

    public struct Lane: Decodable, Equatable {
        public var id: UInt64
        public var name: String
        /// In thousandths of twice as much as was recorded.
        public var blend = 500
        /// Left out if it is none.
        public var voice: String?
    }

    public struct Part: Decodable, Equatable {
        public var id: UInt64
        public var name: String
        /// Left out while false, as is `solo`.
        public var mute: Bool?
        public var solo: Bool?
        public var levelCentiDb = 0
        /// In thousandths, from left to right and from the front to the back.
        public var pan: Int? = 0
        public var distance: Int? = 0
        /// Left out while empty, as is `makeRoom`.
        public var effects: [Effect]?
        public var makeRoom: [MakeRoom]?
        public var lanes: [Lane]?
        /// What plays its notes; left out if there is none.
        public var instrument: Instrument?
    }

    public struct Instrument: Decodable, Equatable {
        public var kind: String
        /// By their names in the song. Those left out are as the kind has them.
        public var settings: [String: Setting]?
    }

    /// Something a part's sound goes through.
    public struct Effect: Decodable, Equatable {
        public var id: UInt64
        public var kind: String
        /// Left out while false.
        public var bypass: Bool?
        /// How much of it there is, in thousandths.
        public var blend: Int
        /// Only an EQ has them.
        public var bands: [EffectBand]?
    }

    /// Of a band of an EQ, what the app uses.
    public struct EffectBand: Decodable, Equatable {
        public var on: Bool?
        public var shape: String?
        public var placement: String?
        public var frequencyCentiHz: Int?
        public var gainCentiDb: Int?
    }

    /// What a part steps back for, while that is heard in a range.
    public struct MakeRoom: Decodable, Equatable {
        /// A part, or a lane of one.
        public var key: UInt64
        public var band: String
        /// In thousandths.
        public var amount: Int

        enum CodingKeys: String, CodingKey {
            case key = "for"
            case band, amount
        }
    }

    public struct Clip: Decodable, Equatable {
        public var id: UInt64
        public var part: UInt64
        public var take: UInt64
        /// Where in the recording it starts.
        public var sourceOffsetFrames: Int64
        public var gainCentiDb: Int
        public var fadeInFrames: Int64
        public var fadeOutFrames: Int64
        /// Left out in none.
        public var lane: UInt64?
        public var at: Place?
    }

    /// Ticks from the start of a section, or without one of the song.
    public struct Place: Decodable, Equatable {
        public var section: UInt64?
        public var tick: Int
    }

    /// Of notes played on a keyboard, what the app uses.
    public struct NoteClip: Decodable, Equatable {
        public var id: UInt64
        public var part: UInt64
        public var lane: UInt64?
    }

    /// A recording.
    public struct Take: Decodable, Equatable {
        public var id: UInt64
        public var file: String
        public var name: String
        public var frames: Int64
        public var sampleRate: UInt32
    }

    public struct TempoPoint: Decodable, Equatable {
        public var tick: Int
        public var milliBpm: Int
        /// Left out if it holds this tempo until the next.
        public var bend: Int?
    }

    public struct Signature: Decodable, Equatable {
        public var tick: Int
        public var beats: Int
        public var unit: Int
    }

    public struct Section: Decodable, Equatable {
        public var id: UInt64
        public var name: String
        public var lengthTicks: Int
        /// Left out if it is the song's.
        public var timeSignature: TimeSignature?
        /// Changes inside it; left out if there are none.
        public var signatures: [Signature]?
        /// Its own; left out if it is the song's throughout.
        public var tempo: [TempoPoint]?
    }

    /// How an arrangement ends, counted back from the end of its last section.
    public struct FadeOut: Decodable, Equatable {
        public var startTicksBeforeEnd: Int
        public var endTicksBeforeEnd: Int
        public var shape: String

        var fields: Any {
            [
                "start_ticks_before_end": startTicksBeforeEnd, "end_ticks_before_end": endTicksBeforeEnd,
                "shape": shape,
            ] as [String: Any]
        }
    }

    public struct Arrangement: Decodable, Equatable {
        public var id: UInt64
        public var name: String
        /// Left out without one.
        public var fadeOut: FadeOut?
    }

    public var title: String
    public var key: Key
    public var tempoMilliBpm: Int
    public var timeSignature: TimeSignature
    public var parts: [Part]
    public var sections: [Section]
    public var arrangements: [Arrangement]
    public var activeArrangement: UInt64
    /// Left out without one.
    public var capo: Int?
    /// Left out until one is chosen.
    public var studioRoom: String?
    public var clips: [Clip]
    public var takes: [Take]
    /// Left out while empty.
    public var noteClips: [NoteClip]?

    /// Quarter notes a minute, without needless decimals.
    public var tempo: String { Self.tempo(tempoMilliBpm) }

    static func tempo(_ milliBpm: Int) -> String {
        let whole = milliBpm / 1000
        let rest = String(milliBpm % 1000 + 1000).dropFirst()
        let decimals = String(rest.reversed().drop { $0 == "0" }.reversed())
        return decimals.isEmpty ? "\(whole)" : "\(whole).\(decimals)"
    }

    /// The sample rates of the recordings in use. The engine plays only a song
    /// that has one, at that rate.
    var sampleRates: Set<UInt32> {
        let used = Set(clips.map(\.take))
        return Set(takes.filter { used.contains($0.id) }.map(\.sampleRate))
    }

    public var summary: String { "\(key.tonic) \(key.mode) · \(tempo) BPM · \(timeSignature)" }
}

/// A change to the song. The names are those of `Op` in the engine's
/// `tonewood-project`.
public enum SongEdit: Equatable {
    case title(String)
    case key(tonic: String, mode: String)
    case tempo(milliBpm: Int)
    case timeSignature(Song.TimeSignature)
    case mute(BandPart, Bool)
    case solo(BandPart, Bool)
    case level(BandPart, centiDb: Int)
    case renameSection(UInt64, String)
    case capo(Int)
    /// In thousandths.
    case place(BandPart, pan: Int, distance: Int)
    case room(StudioRoom)
    case fadeOut(UInt64, Song.FadeOut?)
    /// In place of any the part has, which `nil` takes away.
    case instrument(BandPart, InstrumentKind?)
    case preset(BandPart, SynthPreset, levelCentiDb: Int)
    /// Some settings of the instrument there is, and what they are called.
    case instrumentSettings(BandPart, String, [String: Song.Setting], gesture: String?)

    /// Edits in a row that move the same control are undone together.
    var gesture: String? {
        switch self {
        case .level(let part, _): "level \(part.id)"
        case .place(let part, _, _): "place \(part.id)"
        case .instrumentSettings(let part, _, _, let gesture): gesture.map { "instrument \(part.id) \($0)" }
        default: nil
        }
    }
    /// Takes a recording off the timeline. It stays in the song.
    case setAside(clip: UInt64, take: String)
    /// Notes have no take to stay in: only undo brings them back.
    case removeNotes([UInt64], from: BandPart)

    /// What undoing it is called.
    var label: String {
        switch self {
        case .title: "Title changed"
        case .key: "Key changed"
        case .tempo: "Tempo changed"
        case .timeSignature: "Time signature changed"
        case .mute(let part, let on): "\(part.shortName) \(on ? "muted" : "unmuted")"
        case .solo(let part, let on): "\(part.shortName) solo \(on ? "on" : "off")"
        case .level(let part, _): "\(part.shortName) level changed"
        case .setAside(_, let take): "Set aside \(take)"
        case .removeNotes(_, let part): "Took out the last notes of \(part.shortName)"
        case .renameSection: "Section renamed"
        case .capo: "Capo changed"
        case .place(let part, _, _): "\(part.shortName) moved on the stage"
        case .room(let room): "Room changed to \(room.title.lowercased())"
        case .fadeOut(_, let fade): fade == nil ? "Fade-out removed" : "Fade-out changed"
        case .instrument(let part, let kind): "\(part.shortName): \(kind?.title.lowercased() ?? "no instrument")"
        case .preset(let part, let preset, _): "\(part.shortName): \(preset.rawValue) sound"
        case .instrumentSettings(let part, let what, _, _): "\(part.shortName) \(what) changed"
        }
    }

    var operations: [[String: Any]] {
        switch self {
        case .title(let title): [["set_title": title]]
        case .key(let tonic, let mode): [["set_key": ["tonic": tonic, "mode": mode]]]
        case .tempo(let milliBpm): [["set_tempo": ["milli_bpm": milliBpm]]]
        case .timeSignature(let to): [["set_time_signature": ["beats": to.beats, "unit": to.unit]]]
        case .mute(let part, let on): [["set_mute": ["part": part.id, "mute": on]]]
        case .solo(let part, let on): [["set_solo": ["part": part.id, "solo": on]]]
        case .level(let part, let centiDb): [["set_level": ["part": part.id, "centi_db": centiDb]]]
        case .setAside(let clip, _): [["remove_clip": ["clip": clip]]]
        case .removeNotes(let clips, _): clips.map { ["remove_note_clip": ["note_clip": $0]] }
        case .renameSection(let id, let name): [["rename_section": ["section": id, "name": name] as [String: Any]]]
        case .capo(let fret): [["set_capo": fret]]
        case .place(let part, let pan, let distance):
            [
                ["set_pan": ["part": part.id, "pan": pan]],
                ["set_distance": ["part": part.id, "distance": distance]],
            ]
        case .room(let room): [["set_studio_room": room.rawValue]]
        case .fadeOut(let arrangement, let fade):
            [["set_fade_out": ["arrangement": arrangement, "fade_out": fade?.fields ?? NSNull()] as [String: Any]]]
        case .instrument(let part, let kind?): [["set_instrument": ["owner": part.id, "kind": kind.rawValue]]]
        case .instrument(let part, nil): [["remove_instrument": ["owner": part.id]]]
        case .preset(let part, let preset, let level):
            [
                [
                    "set_instrument": [
                        "owner": part.id, "kind": InstrumentKind.synth.rawValue, "preset": preset.rawValue,
                        "settings": ["level_centi_db": level],
                    ] as [String: Any]
                ]
            ]
        case .instrumentSettings(let part, _, let settings, _):
            [["change_instrument": ["owner": part.id, "settings": settings.mapValues(\.json)] as [String: Any]]]
        }
    }
}

public enum SaveState: Equatable {
    case saved, saving
    case failed(String)
}

/// A song file open for writing. Edits save themselves. Use it from any
/// thread; what waits for the disk says so.
public final class SongFile: @unchecked Sendable {
    /// Why something could not be done.
    public struct Problem: Error, Equatable {
        public var code: Int32
        public var text: String

        var isMissingAudio: Bool { code == TONEWOOD_SONG_AUDIO_MISSING }
    }

    /// A song and what its file told about it.
    struct Contents: Decodable {
        var song: Song
        var nextId: UInt64
        var undo: String?
        var redo: String?
        var recoveredEdits: Int
        var problems: [String]
        var missingAudio: [String]
    }

    /// Where things lie in the song. Times are frames at `layoutRate`,
    /// whatever rate the song plays at.
    struct Layout: Decodable, Equatable {
        struct Clip: Decodable, Equatable {
            var id: UInt64
            var start: Int64
            var end: Double
        }

        /// All of a recording, where it was played, heard there or not.
        struct Take: Decodable, Equatable {
            var id: UInt64
            var part: UInt64
            var start: Int64
            var end: Double
            /// Its frame at `start`.
            var sourceOffsetFrames: Int64
        }

        /// What was played on a keyboard.
        struct NoteClip: Decodable, Equatable {
            var id: UInt64
            var part: UInt64
            var lane: UInt64?
            var start: Int64
            var end: Int64
            /// Each its start, its end and its key; 60 is middle C.
            var notes: [[Int64]]
        }

        var sections: [SongSection]
        var clips: [Clip]
        var noteClips: [NoteClip] = []
        var takes: [Take] = []
        var lanes: [Lane] = []

        /// Where a lane is within its part, in thousandths.
        struct Lane: Decodable, Equatable {
            var id: UInt64
            var pan: Int
        }
    }

    static let layoutRate = Double(TONEWOOD_LAYOUT_RATE)

    public let url: URL
    let handle: OpaquePointer

    private init(_ url: URL, _ handle: OpaquePointer) {
        self.url = url
        self.handle = handle
    }

    /// Waits for the disk if the song was not saved just before.
    deinit { tonewood_song_close(handle) }

    /// Waits for the disk. `url` must not exist yet.
    static func create(at url: URL, title: String) -> Result<SongFile, Problem> {
        make(url) { tonewood_song_create(url.path, title, $0) }
    }

    /// Waits for the disk.
    static func open(_ url: URL) -> Result<SongFile, Problem> {
        make(url) { tonewood_song_open(url.path, $0) }
    }

    private static func make(
        _ url: URL, _ call: (UnsafeMutablePointer<TonewoodSongResult>) -> OpaquePointer?
    ) -> Result<SongFile, Problem> {
        var handle: OpaquePointer?
        if let problem = problem(of: { handle = call($0) }) { return .failure(problem) }
        guard let handle else { return .failure(Problem(code: TONEWOOD_SONG_INTERNAL, text: "")) }
        return .success(SongFile(url, handle))
    }

    static func problem(of call: (UnsafeMutablePointer<TonewoodSongResult>) -> Void) -> Problem? {
        var result = TonewoodSongResult()
        call(&result)
        return result.code == TONEWOOD_SONG_OK ? nil : Problem(code: result.code, text: string(result.text))
    }

    func contents() -> Contents? { Self.decoded(tonewood_song_json(handle)) }

    /// Does not wait for the disk.
    func layout() -> Layout? { Self.decoded(tonewood_song_layout(handle)) }

    private static func decoded<Value: Decodable>(_ json: UnsafeMutablePointer<CChar>?) -> Value? {
        guard let json else { return nil }
        defer { tonewood_string_free(json) }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try? decoder.decode(Value.self, from: Data(bytes: json, count: strlen(json)))
    }

    func edit(_ edit: SongEdit) -> Problem? {
        self.edit(edit, edit.operations)
    }

    func edit(_ edit: LaneEdit) -> Problem? { apply(edit.operations, edit.label, edit.gesture) }

    /// `edit` as other `operations`, which do more than its own.
    func edit(_ edit: SongEdit, _ operations: [[String: Any]]) -> Problem? {
        apply(operations, edit.label, edit.gesture)
    }

    private func apply(_ operations: [[String: Any]], _ label: String, _ gesture: String?) -> Problem? {
        guard let data = try? JSONSerialization.data(withJSONObject: operations) else {
            return Problem(code: TONEWOOD_SONG_BAD_ARGUMENT, text: "")
        }
        let operations = String(decoding: data, as: UTF8.self)
        return Self.problem {
            if let gesture {
                tonewood_song_drag(handle, gesture, label, operations, $0)
            } else {
                tonewood_song_edit(handle, label, operations, $0)
            }
        }
    }

    /// Shapes recordings that are one to the eye. With a `gesture`, edits in a
    /// row are undone together until `endDrag`.
    func shape(_ clips: [UInt64], _ shape: Shape, name: String, gesture: String?) -> Problem? {
        Self.problem {
            tonewood_song_shape(handle, gesture, shape.label(for: name), clips, UInt32(clips.count), shape.json, $0)
        }
    }

    /// Changes which sections follow one another. Each keeps its own bars of
    /// every recording.
    func arrange(_ edit: SectionEdit, in arrangement: UInt64) -> Problem? {
        guard let data = try? JSONSerialization.data(withJSONObject: edit.operations(in: arrangement)) else {
            return Problem(code: TONEWOOD_SONG_BAD_ARGUMENT, text: "")
        }
        return Self.problem { tonewood_song_arrange(handle, edit.label, String(decoding: data, as: UTF8.self), $0) }
    }

    func setWords(_ text: String, of section: SongSection) -> Problem? {
        Self.problem { tonewood_song_set_words(handle, "Words changed", section.id, text, $0) }
    }

    /// What moves a control from now on is undone apart from what did before.
    func endDrag() { tonewood_song_end_drag(handle) }

    func undo() -> Problem? { Self.problem { tonewood_song_undo(handle, 0, $0) } }
    func redo() -> Problem? { Self.problem { tonewood_song_undo(handle, 1, $0) } }

    /// A new file in the song's folder to record a take called `name` into.
    func takePath(named name: String) -> Result<String, Problem> {
        var path: String?
        let problem = Self.problem { result in
            guard let text = tonewood_song_take_path(handle, name, result) else { return }
            path = String(cString: text)
            tonewood_string_free(text)
        }
        guard let path else { return .failure(problem ?? Problem(code: TONEWOOD_SONG_INTERNAL, text: "")) }
        return .success(path)
    }

    /// Puts a finished take on `part`, where it was played, `latency` frames
    /// earlier than it was recorded. Waits for the disk.
    func addTake(at path: String, to part: BandPart.ID, name: String, latency: UInt32) -> Problem? {
        Self.problem {
            tonewood_song_add_take(handle, path, part, name, "Recorded \(name)", latency, $0)
        }
    }

    /// As `addTake`, for one that only counts from transport frame
    /// `stretch.lowerBound` up to its end, in place of what is there.
    func addPunched(
        at path: String, to part: BandPart.ID, name: String, latency: UInt32, in stretch: Range<UInt64>
    ) -> Problem? {
        Self.problem {
            tonewood_song_add_punched(
                handle, path, part, name, "Punched in \(name)", latency, stretch.lowerBound,
                stretch.upperBound, $0)
        }
    }

    /// Puts the notes that `engine` recorded last, which were `played` then, on
    /// `part`, in place of those it has in `stretch`. Refused if there are none
    /// in it. Waits for the disk.
    func addNotes(
        _ played: Played, from engine: Engine, to part: BandPart, latency: UInt32, in stretch: Range<UInt64>
    ) -> Problem? {
        Self.problem {
            tonewood_song_add_notes(
                handle, engine.bridge, part.id, "Recorded notes on \(part.shortName)", latency, played.position ?? 0,
                played.first, played.frames, stretch.lowerBound, stretch.upperBound, $0)
        }
    }

    /// As `addPunched`, for one made while the stretch was repeated: each pass
    /// becomes a take, and the last whole one is heard.
    func addLooped(
        at path: String, to part: BandPart.ID, name: String, latency: UInt32, in stretch: Range<UInt64>
    ) -> Problem? {
        Self.problem {
            tonewood_song_add_looped(
                handle, path, part, name, "Recorded \(name)", latency, stretch.lowerBound, stretch.upperBound,
                $0)
        }
    }

    /// Has a recording heard in a stretch of the song, counted at its own
    /// sample rate, in place of what its part has there.
    func choose(_ take: Song.Take, in stretch: Range<UInt64>) -> Problem? {
        Self.problem {
            tonewood_song_choose_take(
                handle, "Chose \(take.name)", take.id, stretch.lowerBound, stretch.upperBound, $0)
        }
    }

    /// Puts the part of a file that was `played` on `part`, at transport frame
    /// `start`, and the notes that `from` kept with it on theirs. Without a file
    /// there are only notes. Waits for the disk.
    func addPlayed(
        _ played: Played, at path: String?, to part: BandPart.ID, notes: (from: Engine, part: BandPart.ID)?,
        name: String, start: UInt64
    ) -> Problem? {
        Self.problem {
            tonewood_song_add_played(
                handle, notes?.from.bridge, path, part, notes?.part ?? part, name, "Kept \(name)",
                start, played.first, played.frames, $0)
        }
    }

    /// Writes the whole song and waits for the disk. A problem only if a change
    /// is not on disk in any form.
    func save() -> Problem? {
        let problem = Self.problem { tonewood_song_save(handle, $0) }
        var status = TonewoodSaveStatus()
        if problem != nil, tonewood_song_save_status(handle, &status) == TONEWOOD_OK, status.unsaved == 0 {
            return nil
        }
        return problem
    }

    var saveState: SaveState {
        var status = TonewoodSaveStatus()
        guard tonewood_song_save_status(handle, &status) == TONEWOOD_OK else { return .saving }
        switch status.state {
        case UInt32(TONEWOOD_SAVE_SAVED): return .saved
        case UInt32(TONEWOOD_SAVE_SAVING): return .saving
        default: return .failed(string(status.text))
        }
    }

    /// Where a transport frame is in the song. Does not wait for the disk.
    func place(atFrame frame: Double, sampleRate: Double) -> SongPlace? {
        var place = TonewoodPlace()
        guard tonewood_song_place(handle, UInt32(sampleRate), frame, &place) == TONEWOOD_OK else { return nil }
        return SongPlace(
            position: SongPosition(bar: Int(place.bar), beat: Int(place.beat)), barPart: place.bar_part)
    }

    /// The beats in each of `count` bars from `firstBar`, counted from 0.
    func beatsInBars(from firstBar: Int, count: Int) -> [Int]? {
        var beats = [UInt32](repeating: 0, count: count)
        let code = tonewood_song_bars(handle, Int64(firstBar) + 1, &beats, UInt32(count))
        return code == TONEWOOD_OK ? beats.map(Int.init) : nil
    }

    /// When as many bars as show go by, from `firstBar`, counted from 0.
    func page(from firstBar: Int) -> TimelinePage? {
        var frames = [Int64](repeating: 0, count: Timeline.barsShown * TimelinePage.pointsPerBar + 1)
        let code = tonewood_song_grid(
            handle, Int64(firstBar) + 1, UInt32(TimelinePage.pointsPerBar), &frames, UInt32(frames.count))
        return code == TONEWOOD_OK ? TimelinePage(firstBar: firstBar, frames: frames) : nil
    }

    /// The next `count` peaks of a recording, from peak `first`. Waits for the
    /// disk, but edits need not wait for it.
    func peaks(of take: UInt64, from first: Int, count: Int) -> Result<[SIMD2<Float>], Problem> {
        var peaks = [SIMD2<Float>](repeating: .zero, count: count)
        let problem = peaks.withUnsafeMutableBytes { bytes in
            Self.problem {
                tonewood_song_waveform(
                    handle, take, UInt64(first * Waveform.framesPerPeak), UInt32(Waveform.framesPerPeak),
                    bytes.bindMemory(to: Float.self).baseAddress, UInt32(count), $0)
            }
        }
        return problem.map { .failure($0) } ?? .success(peaks)
    }
}
