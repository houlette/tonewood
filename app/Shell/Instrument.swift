import Foundation

/// An instrument the app can choose and adjust.
public enum InstrumentKind: String, CaseIterable, Identifiable {
    case organ
    case electricPiano = "electric_piano"
    case synth

    public var id: Self { self }

    public var title: String {
        switch self {
        case .organ: "Organ"
        case .electricPiano: "Electric piano"
        case .synth: "Synth"
        }
    }

    /// Within a sentence.
    var named: String { (self == .synth ? "a " : "an ") + title.lowercased() }

    public var help: String {
        switch self {
        case .organ: "Drawbars and a rotary speaker"
        case .electricPiano: "Tines or reeds, struck by hammers"
        case .synth: "Two oscillators and a filter, with sounds to start from"
        }
    }

    var dials: [Dial] {
        switch self {
        case .organ:
            [
                Dial("click", "Key click", "The click as a key makes contact", 700, .share),
                Dial("drive", "Drive", "How hard the organ's preamp is pushed, from clean to growling", 0, .share),
                .level,
            ]
        case .electricPiano:
            [
                Dial("bark", "Bark", "How rough it gets when it is played hard", 500, .share),
                Dial("bell", "Bell", "How much ring there is at the start of each note", 500, .share),
                Dial("tremolo", "Tremolo", "How far its loudness swings", 0, .share),
                Dial("tremolo_milli_hz", "Tremolo speed", "How often it swings", 5_000, .rate(1...12)),
                .level,
            ]
        case .synth:
            [
                Dial(
                    "cutoff_centi_hz", "Brightness", "How high the filter lets sound through", 400_000,
                    .pitch(2_000...2_000_000)),
                Dial("resonance", "Edge", "How much the filter rings where it cuts off", 100, .share),
                Dial("attack_us", "Fade-in", "How long a note takes to reach full level", 4_000, .time(1_000...5_000_000)),
                Dial(
                    "release_us", "Ring-out", "How long a note goes on after the key is let go", 250_000,
                    .time(5_000...10_000_000)),
                Dial("lfo_cents", "Vibrato", "How far the pitch wavers", 0, .cents),
                .level,
            ]
        }
    }
}

/// Where the organ's rotary speaker is, by the names players use.
public enum OrganSpeaker: String, CaseIterable, Identifiable {
    case chorale, brake, tremolo, off

    public var id: Self { self }

    public var title: String { rawValue.capitalized }

    public var help: String {
        switch self {
        case .chorale: "Turn the speaker slowly"
        case .brake: "Stop the speaker from turning"
        case .tremolo: "Turn the speaker fast"
        case .off: "Play the organ without its rotary speaker"
        }
    }

    var settings: [String: Song.Setting] {
        switch self {
        case .chorale: ["rotary": .on(true), "rotary_speed": .text("slow")]
        case .brake: ["rotary": .on(true), "rotary_speed": .text("brake")]
        case .tremolo: ["rotary": .on(true), "rotary_speed": .text("fast")]
        case .off: ["rotary": .on(false)]
        }
    }
}

/// The ping at the start of a note, by the harmonic it sounds.
public enum OrganPercussion: String, CaseIterable, Identifiable {
    case off, second, third

    public var id: Self { self }

    public var title: String {
        switch self {
        case .off: "Off"
        case .second: "2nd"
        case .third: "3rd"
        }
    }

    public var help: String {
        switch self {
        case .off: "Play without percussion"
        case .second:
            "Add a ping an octave up when you strike a key with no other held. The 1′ drawbar is silent meanwhile."
        case .third:
            "Add a ping an octave and a fifth up when you strike a key with no other held. The 1′ drawbar is silent meanwhile."
        }
    }

    /// Within a sentence.
    var named: String { self == .off ? "off" : "\(title) harmonic" }

    var settings: [String: Song.Setting] {
        self == .off
            ? ["percussion": .on(false)] : ["percussion": .on(true), "percussion_harmonic": .text(rawValue)]
    }
}

/// How the organ's percussion sounds. Each is a switch of its own.
public enum PercussionTouch: String, CaseIterable, Identifiable {
    case soft, slow

    public var id: Self { self }
    public var title: String { rawValue.capitalized }

    public var help: String {
        switch self {
        case .soft: "Make the percussion half as loud"
        case .slow: "Let the percussion ring for longer: it dies away in 4 seconds, not 1"
        }
    }

    var setting: String { "percussion_\(rawValue)" }

    func named(_ on: Bool) -> String {
        switch self {
        case .soft: on ? "soft" : "normal volume"
        case .slow: on ? "slow" : "fast"
        }
    }
}

/// The organ's own vibrato, before its speaker, by the names on its knob.
public enum OrganVibrato: String, CaseIterable, Identifiable {
    case off, v1, v2, v3, c1, c2, c3

    public var id: Self { self }
    public var title: String { self == .off ? "Off" : rawValue.uppercased() }

    /// In full, for a menu.
    public var description: String {
        switch self {
        case .off: "Off"
        case .v1: "V1: slight vibrato"
        case .v2: "V2: medium vibrato"
        case .v3: "V3: deep vibrato"
        case .c1: "C1: slight chorus"
        case .c2: "C2: medium chorus"
        case .c3: "C3: deep chorus"
        }
    }
}

public enum PianoModel: String, CaseIterable, Identifiable {
    case tine, reed

    public var id: Self { self }
    public var title: String { self == .tine ? "Tines" : "Reeds" }

    public var help: String {
        self == .tine ? "Bell-like, in the manner of a Rhodes" : "Reedier and rougher, in the manner of a Wurlitzer"
    }

    /// Only the tremolo of the tines moves from side to side.
    var settings: [String: Song.Setting] { ["model": .text(rawValue), "pan": .on(self == .tine)] }
}

/// A sound the synth can start from. The song does not say which it was.
public enum SynthPreset: String, CaseIterable, Identifiable {
    case saw, bass, pad, pluck, glass

    public var id: Self { self }
    public var title: String { rawValue.capitalized }
    public var help: String { "Start again from the \(rawValue) sound. The volume stays." }
}

/// A drawbar of the organ.
public struct Drawbar: Equatable, Identifiable {
    /// From the left.
    public var id: Int
    /// The length of its pipe, as on the organ.
    public var feet: String
    public var value: Int

    public static let values = 0...8
    static let manual = ["16′", "5⅓′", "8′", "4′", "2⅔′", "2′", "1⅗′", "1⅓′", "1′"]
    static let pedals = ["16′", "8′"]
}

/// A slider of an instrument, as it is for one part.
public struct InstrumentControl: Equatable, Identifiable {
    /// The setting's name in the song.
    public var id: String
    public var name: String
    public var help: String
    /// Where the slider is. Its steps need not be even in what they set.
    public var value: Double
    public var range: ClosedRange<Double>
    var step: Double
    public var text: String
}

/// How a slider sets a number of an instrument.
struct Dial {
    enum Scale {
        /// Thousandths, as percent.
        case share
        /// Hundredths of a dB.
        case level
        /// Thousandths of a hertz.
        case rate(ClosedRange<Double>)
        /// Even steps in pitch, for hundredths of a hertz.
        case pitch(ClosedRange<Double>)
        /// Even steps in proportion, for microseconds.
        case time(ClosedRange<Double>)
        case cents
    }

    var setting: String
    var name: String
    var help: String
    /// What a song that leaves it out means.
    var missing: Int
    var scale: Scale

    init(_ setting: String, _ name: String, _ help: String, _ missing: Int, _ scale: Scale) {
        (self.setting, self.name, self.help, self.missing, self.scale) = (setting, name, help, missing, scale)
    }

    static let level = Dial("level_centi_db", "Volume", "How loud the instrument is, before the part's effects", 0, .level)

    var range: ClosedRange<Double> {
        switch scale {
        case .share, .pitch, .time, .cents: 0...100
        case .level: BandPart.levels
        case .rate(let hz): hz
        }
    }

    var step: Double {
        switch scale {
        case .share, .cents: 1
        case .level, .pitch, .time: 0.5
        case .rate: 0.1
        }
    }

    func stored(at value: Double) -> Int {
        let stored =
            switch scale {
            case .share: value * 10
            case .level: value * 100
            case .rate: value * 1000
            case .cents: value
            case .pitch(let ends), .time(let ends):
                ends.lowerBound * pow(ends.upperBound / ends.lowerBound, value / 100)
            }
        return Int(stored.rounded())
    }

    /// At one of its steps, so that a slider that was not moved sets nothing.
    func value(of stored: Int) -> Double {
        let stored = Double(stored)
        let value =
            switch scale {
            case .share: stored / 10
            case .level: stored / 100
            case .rate: stored / 1000
            case .cents: stored
            case .pitch(let ends), .time(let ends):
                100 * log(max(stored, 1) / ends.lowerBound) / log(ends.upperBound / ends.lowerBound)
            }
        return (value / step).rounded() * step
    }

    func text(of stored: Int) -> String {
        switch scale {
        case .share: "\(Int((Double(stored) / 10).rounded()))%"
        case .level: BandPart.text(ofLevel: Double(stored) / 100)
        case .rate: "\(Self.short(Double(stored) / 1000)) Hz"
        case .cents: "\(stored) cents"
        case .pitch:
            stored < 100_000 ? "\(stored / 100) Hz" : "\(Self.short(Double(stored) / 100_000)) kHz"
        case .time: stored < 1_000_000 ? "\(stored / 1000) ms" : "\(Self.short(Double(stored) / 1_000_000)) s"
        }
    }

    /// With one decimal.
    private static func short(_ value: Double) -> String {
        let tenths = Int((value * 10).rounded())
        return "\(tenths / 10).\(tenths % 10)"
    }
}

extension Song {
    /// What a setting of an instrument is set to.
    public enum Setting: Decodable, Equatable {
        case number(Int)
        case text(String)
        case on(Bool)
        /// Something only a newer Tonewood knows.
        case unknown

        public init(from decoder: Decoder) throws {
            let value = try decoder.singleValueContainer()
            if let on = try? value.decode(Bool.self) {
                self = .on(on)
            } else if let number = try? value.decode(Int.self) {
                self = .number(number)
            } else if let text = try? value.decode(String.self) {
                self = .text(text)
            } else {
                self = .unknown
            }
        }

        var json: Any {
            switch self {
            case .number(let number): number
            case .text(let text): text
            case .on(let on): on
            case .unknown: NSNull()
            }
        }
    }
}

extension Song.Instrument {
    /// `nil` for one the app can't adjust.
    public var known: InstrumentKind? { InstrumentKind(rawValue: kind) }

    func number(_ dial: Dial) -> Int {
        if case .number(let number) = settings?[dial.setting] { number } else { dial.missing }
    }

    func text(_ name: String, or missing: String) -> String {
        if case .text(let text) = settings?[name] { text } else { missing }
    }

    public var controls: [InstrumentControl] {
        (known?.dials ?? []).map {
            let stored = number($0)
            return InstrumentControl(
                id: $0.setting, name: $0.name, help: $0.help, value: $0.value(of: stored), range: $0.range,
                step: $0.step, text: $0.text(of: stored))
        }
    }

    /// The set of drawbars its notes are played with: each manual has its own.
    var manual: String { text("manual", or: "upper") }

    public var drawbars: [Drawbar] {
        guard known == .organ else { return [] }
        let (feet, missing) = manual == "pedals" ? (Drawbar.pedals, "80") : (Drawbar.manual, "888000000")
        let digits = text(manual, or: missing).compactMap(\.wholeNumberValue)
        return feet.enumerated().map {
            Drawbar(id: $0, feet: $1, value: digits.indices.contains($0) ? digits[$0] : 0)
        }
    }

    public var speaker: OrganSpeaker? {
        guard known == .organ else { return nil }
        if settings?["rotary"] == .on(false) { return .off }
        switch text("rotary_speed", or: "slow") {
        case "fast": return .tremolo
        case "brake": return .brake
        default: return .chorale
        }
    }

    public var percussion: OrganPercussion? {
        guard known == .organ else { return nil }
        guard settings?["percussion"] == .on(true) else { return .off }
        return text("percussion_harmonic", or: "second") == "third" ? .third : .second
    }

    public func has(_ touch: PercussionTouch) -> Bool { settings?[touch.setting] == .on(true) }

    /// Only the upper manual has it.
    public var canHavePercussion: Bool { known == .organ && manual == "upper" }

    public var vibrato: OrganVibrato? {
        known == .organ ? OrganVibrato(rawValue: text("vibrato", or: "off")) ?? .off : nil
    }

    /// The percussion takes the place of the 1′ drawbar.
    public func isSilenced(_ bar: Drawbar) -> Bool {
        canHavePercussion && percussion != .off && bar.id == 8
    }

    public var pianoModel: PianoModel? {
        known == .electricPiano ? PianoModel(rawValue: text("model", or: "tine")) ?? .tine : nil
    }
}

extension AppModel {
    /// What is below the timeline for the part being edited.
    public enum Editor { case takes, instrument }

    /// Unless one was asked for, the instrument of a part that has one or is
    /// named after keys, and otherwise its takes.
    public var editor: Editor {
        if let askedEditor { return askedEditor }
        return instrument != nil || (song != nil && part.isForKeys && takes.isEmpty) ? .instrument : .takes
    }

    /// Of the part being edited, not of its lanes.
    public var instrument: Song.Instrument? {
        song?.parts.first { $0.id == part.id }?.instrument
    }

    /// Gives the part being edited another instrument, or none. Returns whether
    /// it has that now, as do the next ones.
    @discardableResult public func choose(instrument kind: InstrumentKind?) -> Bool {
        kind?.rawValue == instrument?.kind || change { $0.edit(.instrument(part, kind)) }
    }

    @discardableResult public func start(from preset: SynthPreset) -> Bool {
        guard let instrument, instrument.known == .synth else { return false }
        return change { $0.edit(.preset(part, preset, levelCentiDb: instrument.number(.level))) }
    }

    @discardableResult public func set(speaker: OrganSpeaker) -> Bool {
        guard let now = instrument?.speaker else { return false }
        return now == speaker
            || change { $0.edit(.instrumentSettings(part, "organ speaker", speaker.settings, gesture: nil)) }
    }

    @discardableResult public func set(percussion: OrganPercussion) -> Bool {
        guard let instrument, instrument.canHavePercussion else { return false }
        return instrument.percussion == percussion
            || change { $0.edit(.instrumentSettings(part, "organ percussion", percussion.settings, gesture: nil)) }
    }

    @discardableResult public func set(_ touch: PercussionTouch, _ on: Bool) -> Bool {
        guard let instrument, instrument.canHavePercussion, instrument.percussion != .off else { return false }
        return instrument.has(touch) == on
            || change {
                $0.edit(.instrumentSettings(part, "organ percussion", [touch.setting: .on(on)], gesture: nil))
            }
    }

    @discardableResult public func set(vibrato: OrganVibrato) -> Bool {
        guard let now = instrument?.vibrato else { return false }
        return now == vibrato
            || change {
                $0.edit(.instrumentSettings(part, "organ vibrato", ["vibrato": .text(vibrato.rawValue)], gesture: nil))
            }
    }

    @discardableResult public func set(pianoModel: PianoModel) -> Bool {
        guard let now = instrument?.pianoModel else { return false }
        return now == pianoModel
            || change { $0.edit(.instrumentSettings(part, "electric piano", pianoModel.settings, gesture: nil)) }
    }

    /// Takes where a drawbar was pulled to. `holdLevel` says when it is held.
    public func pull(drawbar index: Int, to value: Int) {
        guard let instrument else { return }
        var bars = instrument.drawbars
        let value = min(max(value, Drawbar.values.lowerBound), Drawbar.values.upperBound)
        guard bars.indices.contains(index), bars[index].value != value else { return }
        bars[index].value = value
        rest()
        edit(
            .instrumentSettings(
                part, "\(bars[index].feet) drawbar", [instrument.manual: .text(bars.map { "\($0.value)" }.joined())],
                gesture: "drawbar \(index)"))
    }

    /// Takes where a slider of the instrument was moved to. `holdLevel` says
    /// when it is held.
    public func moveInstrument(_ id: InstrumentControl.ID, to value: Double) {
        guard let instrument, let control = instrument.controls.first(where: { $0.id == id }),
            let dial = instrument.known?.dials.first(where: { $0.setting == id })
        else { return }
        let new = moved(control.value, to: value, in: control.range, by: control.step)
        guard new != control.value else { return }
        rest()
        edit(
            .instrumentSettings(
                part, "\(instrument.known?.title.lowercased() ?? "") \(dial.name.lowercased())",
                [id: .number(dial.stored(at: new))], gesture: id))
    }

    /// Does what was asked for in words, shows it and says how it is now.
    func run(_ change: InstrumentChange) {
        lens = .sculpt
        askedEditor = .instrument
        let (needed, done): (InstrumentKind?, String)
        switch change {
        case .choose(let kind):
            (needed, done) = (
                nil, kind.map { "\(part.name) is played by \($0.named)." } ?? "\(part.name) has no instrument."
            )
        case .speaker(let speaker): (needed, done) = (.organ, "Organ speaker: \(speaker.title.lowercased()).")
        case .percussion(let percussion): (needed, done) = (.organ, "Organ percussion: \(percussion.named).")
        case .touch(let touch, let on): (needed, done) = (.organ, "Organ percussion: \(touch.named(on)).")
        case .vibrato(let vibrato): (needed, done) = (.organ, "Organ vibrato: \(vibrato.title).")
        case .piano(let model): (needed, done) = (.electricPiano, "Electric piano: \(model.title.lowercased()).")
        case .preset(let preset): (needed, done) = (.synth, "Synth: the \(preset.rawValue) sound.")
        }
        guard song != nil else { return tell("Open a song first.") }
        if let needed, instrument?.known != needed {
            return tell("\(part.name) isn't played by \(needed.named). Choose that first.")
        }
        switch change {
        case .percussion, .touch:
            guard instrument?.canHavePercussion == true else {
                return tell("Only the organ's upper manual has percussion, and \(part.name) plays another.")
            }
            if case .touch = change, instrument?.percussion == .off {
                return tell("The organ's percussion is off. Choose 2nd or 3rd harmonic first.")
            }
        default: break
        }
        let isSo =
            switch change {
            case .choose(let kind): choose(instrument: kind)
            case .speaker(let speaker): set(speaker: speaker)
            case .percussion(let percussion): set(percussion: percussion)
            case .touch(let touch, let on): set(touch, on)
            case .vibrato(let vibrato): set(vibrato: vibrato)
            case .piano(let model): set(pianoModel: model)
            case .preset(let preset): start(from: preset)
            }
        // Otherwise it has been said why not.
        if isSo { tell(done) }
    }
}

/// What Cmd+K can do to the instrument of the part being edited.
public enum InstrumentChange: Equatable {
    case choose(InstrumentKind?)
    case speaker(OrganSpeaker)
    case percussion(OrganPercussion)
    case touch(PercussionTouch, Bool)
    case vibrato(OrganVibrato)
    case piano(PianoModel)
    case preset(SynthPreset)

    static let commands: [Command] =
        InstrumentKind.allCases.map {
            command("Play this part with \($0.named)", "instrument sound choose use keys", .choose($0))
        }
        + [command("Take the instrument off this part", "none remove no", .choose(nil))]
        + OrganSpeaker.allCases.map {
            command(
                "Organ speaker: \($0.title.lowercased())", "leslie rotary slow fast stop spin \($0.help)", .speaker($0))
        }
        + OrganPercussion.allCases.map {
            command("Organ percussion: \($0.named)", "hammond b3 ping attack", .percussion($0))
        }
        + PercussionTouch.allCases.flatMap { touch in
            [true, false].map {
                command("Organ percussion: \(touch.named($0))", "hammond b3 ping decay", .touch(touch, $0))
            }
        }
        + OrganVibrato.allCases.map {
            command("Organ vibrato: \($0.title)", "hammond b3 scanner chorus \($0.description)", .vibrato($0))
        }
        + PianoModel.allCases.map {
            command("Electric piano: \($0.title.lowercased())", "rhodes wurlitzer model instrument", .piano($0))
        }
        + SynthPreset.allCases.map {
            command("Synth: start from \($0.rawValue)", "preset sound instrument", .preset($0))
        }

    private static func command(_ title: String, _ words: String, _ change: InstrumentChange) -> Command {
        Command(title: title, words: words, action: .instrument(change), isCommon: false)
    }
}
