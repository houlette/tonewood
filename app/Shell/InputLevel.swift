import Foundation

/// How loud an input is, as its meters show it.
public struct InputLevel: Equatable {
    public static let segments = 16

    public enum Verdict: Equatable {
        case none, tooQuiet, good, tooLoud

        public var title: String {
            switch self {
            case .none: "No signal"
            case .tooQuiet: "Too quiet"
            case .good: "Level good"
            case .tooLoud: "Too loud"
            }
        }

        /// What to do about it.
        public var advice: String {
            switch self {
            case .none: "Play or sing to see how loud it is."
            case .tooQuiet: "Turn the input up, or move closer to the mic."
            case .good: "Loud enough, with room to spare."
            case .tooLoud: "Turn the input down, or move away from the mic."
            }
        }
    }

    public private(set) var lit = 0
    public private(set) var verdict = Verdict.none

    /// dB of full scale. The bars start at the first and end at 0.
    private static let floor = -48.0
    private static let loud = -3.0
    /// A take that never gets this loud is hard to see and to hear in the song.
    private static let quiet = -24.0
    /// How fast the bars fall, in dB a second.
    private static let fall = 24.0
    /// How long a verdict outlasts what caused it: long enough to read a
    /// warning, and to breathe between lines.
    private static let hold = 2.0
    /// A good level outlasts a rest between phrases, when only the room is heard.
    private static let goodHold = 6.0
    /// How long it is quiet before that is said, as a note may start softly.
    private static let quietDelay = 1.0

    private var level = floor
    private var loudFor = 0.0
    private var heardFor = 0.0
    private var goodFor = 0.0
    private var heardSince = 0.0

    public init() {}

    /// Takes in the highest `peak` (1 is full scale) of the last `seconds`.
    public mutating func update(peak: Float, seconds: Double) {
        let db = peak > 0 ? 20 * log10(Double(peak)) : -.infinity
        level = max(db, level - Self.fall * seconds, Self.floor)
        loudFor = db >= Self.loud ? Self.hold : loudFor - seconds
        heardFor = db > Self.floor ? Self.hold : heardFor - seconds
        let share = min(1, 1 - level / Self.floor)
        lit = Int((share * Double(Self.segments)).rounded(.up))
        goodFor = db >= Self.quiet ? Self.goodHold : goodFor - seconds
        heardSince = heardFor > 0 ? heardSince + seconds : 0
        verdict =
            loudFor > 0
            ? .tooLoud
            : heardFor <= 0 ? .none : goodFor > 0 ? .good : heardSince >= Self.quietDelay ? .tooQuiet : .none
    }
}
