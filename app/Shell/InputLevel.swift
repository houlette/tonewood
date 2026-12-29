import Foundation

/// The loudest input as the bars at the sides of Track show it.
public struct InputLevel: Equatable {
    public static let segments = 16

    public enum Verdict: Equatable {
        case none, good, tooLoud

        public var title: String {
            switch self {
            case .none: "No signal"
            case .good: "Level good"
            case .tooLoud: "Too loud"
            }
        }
    }

    public private(set) var lit = 0
    public private(set) var verdict = Verdict.none

    /// dB of full scale. The bars start at the first and end at 0.
    private static let floor = -48.0
    private static let loud = -3.0
    /// How fast the bars fall, in dB a second.
    private static let fall = 24.0
    /// How long a verdict outlasts what caused it: long enough to read a
    /// warning, and to breathe between lines.
    private static let hold = 2.0

    private var level = floor
    private var loudFor = 0.0
    private var heardFor = 0.0

    public init() {}

    /// Takes in the highest `peak` (1 is full scale) of the last `seconds`.
    public mutating func update(peak: Float, seconds: Double) {
        let db = peak > 0 ? 20 * log10(Double(peak)) : -.infinity
        level = max(db, level - Self.fall * seconds, Self.floor)
        loudFor = db >= Self.loud ? Self.hold : loudFor - seconds
        heardFor = db > Self.floor ? Self.hold : heardFor - seconds
        let share = min(1, 1 - level / Self.floor)
        lit = Int((share * Double(Self.segments)).rounded(.up))
        verdict = loudFor > 0 ? .tooLoud : heardFor > 0 ? .good : .none
    }
}
