import Foundation

/// A button, knob or slider of a MIDI keyboard.
public struct ControlID: Hashable {
    /// What macOS calls the keyboard.
    public var keyboard: String
    /// From 1, as on the keyboard's display.
    public var channel: Int
    public var number: Int

    public init(keyboard: String, channel: Int, number: Int) {
        (self.keyboard, self.channel, self.number) = (keyboard, channel, number)
    }

    var saved: String { "\(channel) \(number) \(keyboard)" }

    init?(saved: String) {
        let parts = saved.split(separator: " ", maxSplits: 2, omittingEmptySubsequences: false)
        guard parts.count == 3, let channel = Int(parts[0]), let number = Int(parts[1]) else { return nil }
        self.init(keyboard: String(parts[2]), channel: channel, number: number)
    }
}

/// What one of them can do.
public enum ControlTarget: String, CaseIterable, Identifiable {
    case play, stop, record, retake, loop, back, forward
    case level, body, detail, glue, tape, vocalRoom, kickRoom, balance

    public var id: Self { self }

    public static let buttons = allCases.filter { !$0.isKnob }
    public static let knobs = allCases.filter(\.isKnob)

    public var isKnob: Bool {
        switch self {
        case .play, .stop, .record, .retake, .loop, .back, .forward: false
        case .level, .body, .detail, .glue, .tape, .vocalRoom, .kickRoom, .balance: true
        }
    }

    /// Knobs turn something of whichever part is selected, except the balance.
    public var title: String {
        switch self {
        case .play: "Play"
        case .stop: "Stop, then go to the start"
        case .record: "Record"
        case .retake: "Try again"
        case .loop: "Repeat the chosen bars"
        case .back: "Back, or try again while recording"
        case .forward: "Next section"
        case .level: "Level"
        case .body: "Body or low end"
        case .detail: "Detail or presence"
        case .glue: "Glue or evenness"
        case .tape: "Tape warmth"
        case .vocalRoom: "Make room for the vocals"
        case .kickRoom: "Make room for the kick"
        case .balance: "Me or the band, in the headphones"
        }
    }

    /// The slider of the Tone Strip that a knob moves.
    public var goal: ToneGoal? {
        switch self {
        case .body: .body
        case .detail: .detail
        case .glue: .glue
        case .tape: .tape
        case .vocalRoom: .room(.vocal)
        case .kickRoom: .room(.kick)
        default: nil
        }
    }

    public init?(goal: ToneGoal) {
        guard let target = Self.allCases.first(where: { $0.goal == goal }) else { return nil }
        self = target
    }
}

/// Which control does what: as the user taught it, or else as an Oxygen 25's
/// transport buttons are when it leaves the factory.
public struct ControlMap: Equatable {
    public private(set) var learned: [ControlID: ControlTarget] = [:]

    /// Of the third generation, on channel 16.
    private static let oxygen: [Int: ControlTarget] = [
        113: .loop, 114: .back, 115: .forward, 116: .stop, 117: .play, 118: .record,
    ]

    public init() {}

    init(saved: [String: String]) {
        for (key, value) in saved {
            if let id = ControlID(saved: key), let target = ControlTarget(rawValue: value) { learned[id] = target }
        }
    }

    var saved: [String: String] {
        Dictionary(uniqueKeysWithValues: learned.map { ($0.key.saved, $0.value.rawValue) })
    }

    public func target(of id: ControlID) -> ControlTarget? {
        if let target = learned[id] { return target }
        guard id.channel == 16, id.keyboard.lowercased().replacingOccurrences(of: " ", with: "").contains("oxygen25")
        else { return nil }
        return Self.oxygen[id.number]
    }

    /// A target has one control on each keyboard.
    mutating func learn(_ target: ControlTarget, from id: ControlID) {
        learned = learned.filter { $0.value != target || $0.key.keyboard != id.keyboard }
        learned[id] = target
    }

    mutating func forget(_ target: ControlTarget) {
        learned = learned.filter { $0.value != target }
    }

    public func isLearned(_ target: ControlTarget) -> Bool { learned.values.contains(target) }

    /// What moves a target, in words.
    public func source(of target: ControlTarget) -> String {
        let taught = learned.filter { $0.value == target }.keys.sorted { $0.saved < $1.saved }
        if !taught.isEmpty {
            return taught.map { "\($0.keyboard), control \($0.number)" }.joined(separator: "; ")
        }
        // Unless that button was taught something else.
        guard let number = Self.oxygen.first(where: { $0.value == target })?.key,
            !learned.contains(where: { $0.key.number == number && $0.key.channel == 16 })
        else { return "Not set" }
        return "On an Oxygen 25, its own button"
    }
}

/// Keeps what a knob controls from jumping to where the knob happens to stand:
/// it takes hold once it has been turned to where the value is.
struct Pickup {
    /// What it holds, and the value it was last given.
    private var held: (what: String, value: Double)?
    private var last: Double?
    /// Two steps of a knob.
    private static let near = 2.0 / 127

    /// Whether a knob turned to `place` may set `what`, which is at `value`,
    /// all from 0 to 1.
    mutating func takes(_ what: String, at value: Double, place: Double) -> Bool {
        defer { last = place }
        if let held, held.what == what, abs(held.value - value) < 1e-6 { return true }
        held = nil
        let passed = last.map { min($0, place) <= value && value <= max($0, place) } ?? false
        return passed || abs(place - value) <= Self.near
    }

    mutating func gave(_ what: String, _ value: Double) { held = (what, value) }
}
