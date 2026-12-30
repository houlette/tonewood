import Foundation
import Tonewood

/// What a slider of the Tone Strip does to a part. Each one shows and sets a
/// value the song has anyway, so that nothing about them is stored.
public enum ToneGoal: Hashable {
    /// Turn a range of the part's EQ up or down.
    case body, detail
    /// How much of its compressor, and of its tape, there is.
    case glue, tape
    /// How far it steps back while another part is heard.
    case room(Room)

    /// The engine's names.
    public enum Room: String {
        case vocal, kick
    }
}

/// A slider of the Tone Strip, as it is for one part.
public struct ToneControl: Equatable, Identifiable {
    public var id: ToneGoal
    public var name: String
    public var help: String
    /// In dB for `body` and `detail`, else in percent.
    public var value: Double

    public var range: ClosedRange<Double> {
        switch id {
        case .body, .detail: -6...6
        case .glue, .tape: 0...100
        case .room: 0...60
        }
    }

    var step: Double { isGain ? 0.5 : 1 }

    private var isGain: Bool { id == .body || id == .detail }

    public var text: String {
        isGain ? BandPart.text(ofLevel: value) : "\(Int(value.rounded()))%"
    }
}

/// How the goals sound on one kind of part. Chosen by judgment, not by ear.
struct ToneRole {
    struct Bell {
        var name: String
        var hz: Int
        var q: Double

        var help: String { "Turns up or down what is around \(hz) Hz, in this part's EQ" }

        /// Whether an EQ's band is the one this goal moves.
        func fits(_ band: Song.EffectBand) -> Bool {
            guard band.on == true, band.shape ?? "bell" == "bell", band.placement ?? "stereo" == "stereo",
                let centiHz = band.frequencyCentiHz
            else { return false }
            return distance(to: centiHz) <= log2(1.5)
        }

        /// In octaves.
        func distance(to centiHz: Int) -> Double { abs(log2(Double(max(1, centiHz)) / Double(100 * hz))) }
    }

    var body: Bell
    var detail: Bell
    var glue: String
    var compressor: String

    /// Songs do not say what a part is, only what it is called.
    static func of(partNamed name: String) -> ToneRole {
        let name = name.lowercased()
        let all: [(words: [String], role: ToneRole)] = [
            (
                ["vocal", "voice", "harmon"],
                ToneRole(
                    body: Bell(name: "Body", hz: 220, q: 0.9), detail: Bell(name: "Presence", hz: 4_000, q: 0.8),
                    glue: "Smoothness", compressor: "opto")
            ),
            (
                ["acoustic"],
                ToneRole(
                    body: Bell(name: "Body", hz: 180, q: 0.9), detail: Bell(name: "Pick detail", hz: 5_000, q: 0.8),
                    glue: "Strum glue", compressor: "bus_glue")
            ),
            (
                ["drum", "percussion", "kit"],
                ToneRole(
                    body: Bell(name: "Thump", hz: 65, q: 0.9), detail: Bell(name: "Snap", hz: 4_500, q: 0.8),
                    glue: "Kit glue", compressor: "bus_glue")
            ),
            (
                ["bass"],
                ToneRole(
                    body: Bell(name: "Low end", hz: 80, q: 0.9),
                    detail: Bell(name: "Finger detail", hz: 1_000, q: 0.8), glue: "Evenness", compressor: "opto")
            ),
            (
                ["guitar", "electric"],
                ToneRole(
                    body: Bell(name: "Body", hz: 250, q: 0.9), detail: Bell(name: "Pick detail", hz: 2_800, q: 0.8),
                    glue: "Strum glue", compressor: "bus_glue")
            ),
            (
                ["keys", "organ", "piano"],
                ToneRole(
                    body: Bell(name: "Body", hz: 250, q: 0.9), detail: Bell(name: "Note clarity", hz: 2_500, q: 0.8),
                    glue: "Chord blend", compressor: "bus_glue")
            ),
        ]
        return all.first { $0.words.contains(where: name.contains) }?.role
            ?? ToneRole(
                body: Bell(name: "Body", hz: 250, q: 0.9), detail: Bell(name: "Detail", hz: 3_000, q: 0.8),
                glue: "Glue", compressor: "vca")
    }

    func bell(for goal: ToneGoal) -> Bell? {
        switch goal {
        case .body: body
        case .detail: detail
        case .glue, .tape, .room: nil
        }
    }
}

extension Song.Part {
    var role: ToneRole { ToneRole.of(partNamed: name) }

    private func first(_ kind: String) -> Song.Effect? { effects?.first { $0.kind == kind } }

    /// The effect that a goal sets something of, if the part has it.
    func effect(for goal: ToneGoal) -> Song.Effect? {
        switch goal {
        case .body, .detail: first("eq")
        case .glue: first("compressor")
        case .tape: first("saturation")
        case .room: nil
        }
    }

    /// What it steps back for in a range, be it all of `other` or one lane.
    func madeRoom(_ room: ToneGoal.Room, for other: Song.Part) -> Song.MakeRoom? {
        let keys = [other.id] + (other.lanes ?? []).map(\.id)
        return makeRoom?.first { $0.band == room.rawValue && keys.contains($0.key) }
    }
}

extension Song.Effect {
    /// The band that a goal moves.
    func band(for bell: ToneRole.Bell) -> Int? {
        let bands = (bands ?? []).enumerated().filter { bell.fits($0.element) }
        return bands.min {
            bell.distance(to: $0.element.frequencyCentiHz ?? 0) < bell.distance(to: $1.element.frequencyCentiHz ?? 0)
        }?.offset
    }

    var isOn: Bool { bypass != true }
}

extension ToneGoal.Room {
    /// The part that room is made for.
    func key(in parts: [Song.Part]) -> Song.Part? {
        let words = self == .vocal ? ["vocal", "voice"] : ["drum", "kit"]
        return parts.first { part in words.contains(where: part.name.lowercased().contains) }
    }
}

extension ToneControl {
    /// The sliders of a part, in the order of the Tone Strip.
    static func all(of part: Song.Part, in parts: [Song.Part]) -> [ToneControl] {
        let role = part.role
        let gain = { (goal: ToneGoal, bell: ToneRole.Bell) in
            let eq = part.effect(for: goal).flatMap { $0.isOn ? $0 : nil }
            let band = eq.flatMap { eq in eq.band(for: bell).flatMap { eq.bands?[$0] } }
            return ToneControl(
                id: goal, name: bell.name, help: bell.help, value: Double(band?.gainCentiDb ?? 0) / 100)
        }
        let amount = { (goal: ToneGoal) in
            part.effect(for: goal).map { $0.isOn ? Double($0.blend) / 10 : 0 } ?? 0
        }
        let rooms = [ToneGoal.Room.vocal, .kick].compactMap { room -> ToneControl? in
            guard let key = room.key(in: parts), key.id != part.id else { return nil }
            return ToneControl(
                id: .room(room), name: room == .vocal ? "Make room for \(key.name)" : "Make room for the kick",
                help: room == .vocal
                    ? "Turns this part down from 1000 to 3500 Hz, only while \(key.name) can be heard"
                    : "Turns this part down from 50 to 110 Hz, only while the kick drum can be heard",
                value: Double(part.madeRoom(room, for: key)?.amount ?? 0) / 10)
        }
        return [
            gain(.body, role.body), gain(.detail, role.detail),
            ToneControl(
                id: .glue, name: role.glue,
                help: "How much of this part's compressor there is: it evens out loud and quiet",
                value: amount(.glue)),
            ToneControl(
                id: .tape, name: "Tape warmth", help: "How much of this part's tape sound there is",
                value: amount(.tape)),
        ] + rooms
    }
}

/// One slider being moved.
public struct ToneEdit {
    var part: Song.Part
    var parts: [Song.Part]
    var control: ToneControl
    var value: Double

    var gesture: String { "tone \(part.id) \(control.id)" }

    var label: String {
        let name = part.name.utf8.count > 60 ? "Part" : part.name
        return "\(name) \(control.name.prefix(1).lowercased())\(control.name.dropFirst().prefix(60)) changed"
    }

    /// Adds the effect the goal works with, if the part has none: tone first,
    /// then what evens it out, then tape, before any space around them.
    var adding: [String: Any]? {
        guard part.effect(for: control.id) == nil else { return nil }
        let (kind, settings): (String, [String: Any])
        switch control.id {
        case .body, .detail: (kind, settings) = ("eq", [:])
        case .glue:
            // Lets most playing through some 6 dB down, and gives half back.
            (kind, settings) = (
                "compressor",
                ["character": part.role.compressor, "threshold_centi_db": -2_400, "makeup_centi_db": 300]
            )
        case .tape: (kind, settings) = ("saturation", ["character": "tape"])
        case .room: return nil
        }
        let order = ["eq", "de_esser", "compressor", "saturation"]
        let rank = { order.firstIndex(of: $0) ?? order.count }
        let effects = part.effects ?? []
        let index = effects.firstIndex { rank($0.kind) > rank(kind) } ?? effects.count
        return ["add_effect": ["owner": part.id, "index": index, "kind": kind, "settings": settings]]
    }

    /// Sets the value, once the part has the effect. `nil` if its EQ has no
    /// band left for it.
    var setting: [[String: Any]]? {
        if case .room(let room) = control.id {
            guard let key = room.key(in: parts) else { return nil }
            let amount = Int((value * 10).rounded())
            let made = part.madeRoom(room, for: key)?.key ?? key.id
            return [
                [
                    "set_make_room": [
                        "part": part.id, "key": made, "band": room.rawValue,
                        "amount": amount > 0 ? amount as Any : NSNull(),
                    ]
                ]
            ]
        }
        guard let effect = part.effect(for: control.id) else { return nil }
        let on: [[String: Any]] = effect.isOn ? [] : [["set_effect_bypass": ["effect": effect.id, "bypass": false]]]
        guard let bell = part.role.bell(for: control.id) else {
            return on + [["set_effect_blend": ["effect": effect.id, "blend": Int((value * 10).rounded())]]]
        }
        let gain = Int((value * 100).rounded())
        if let band = effect.band(for: bell) {
            return on + [["set_effect": ["effect": effect.id, "band": band, "settings": ["gain_centi_db": gain]]]]
        }
        let bands = effect.bands ?? []
        let unused = bands.count < Self.mostBands ? bands.count : bands.firstIndex { $0.on != true }
        guard let unused else { return nil }
        let settings: [String: Any] = [
            "on": true, "shape": "bell", "placement": "stereo", "frequency_centi_hz": 100 * bell.hz,
            "q": Int((bell.q * 1000).rounded()), "gain_centi_db": gain, "range_centi_db": 0,
        ]
        return on + [["set_effect": ["effect": effect.id, "band": unused, "settings": settings]]]
    }

    private static let mostBands = 12
}

/// What a part's EQ does, for drawing.
public enum ToneCurve {
    public static let pitches = 30.0...16_000.0
    /// What the picture has room for, up and down.
    public static let most = 12.0
}

extension SongFile {
    /// Moves a slider of the Tone Strip. All of one drag is one undo step.
    func edit(_ edit: ToneEdit) -> Problem? {
        var edit = edit
        if let adding = edit.adding {
            if let problem = drag([adding], edit) { return problem }
            // To know the new effect by its number.
            guard let parts = contents()?.song.parts, let part = parts.first(where: { $0.id == edit.part.id })
            else { return Problem(code: TONEWOOD_SONG_INTERNAL, text: "") }
            (edit.parts, edit.part) = (parts, part)
        }
        guard let setting = edit.setting else {
            return Problem(code: TONEWOOD_SONG_REFUSED, text: "this part's EQ has no band left")
        }
        return drag(setting, edit)
    }

    private func drag(_ operations: [[String: Any]], _ edit: ToneEdit) -> Problem? {
        guard let data = try? JSONSerialization.data(withJSONObject: operations) else {
            return Problem(code: TONEWOOD_SONG_BAD_ARGUMENT, text: "")
        }
        return Self.problem {
            tonewood_song_drag(handle, edit.gesture, edit.label, String(decoding: data, as: UTF8.self), $0)
        }
    }

    /// How far a part's EQ turns each of `count` pitches up or down, in dB.
    func toneCurve(of part: BandPart.ID, count: Int) -> [Double] {
        var db = [Float](repeating: 0, count: count)
        let (low, high) = (ToneCurve.pitches.lowerBound, ToneCurve.pitches.upperBound)
        guard tonewood_song_eq_curve(handle, part, low, high, &db, UInt32(count)) == TONEWOOD_OK else { return [] }
        return db.map(Double.init)
    }
}
