/// The four views of a song, Cmd+1 to Cmd+4.
public enum Lens: Int, CaseIterable, Identifiable {
    case write = 1, track, sculpt, stage

    public var id: Int { rawValue }

    public var title: String {
        switch self {
        case .write: "Write"
        case .track: "Track"
        case .sculpt: "Sculpt"
        case .stage: "Stage & Master"
        }
    }
}

/// The Band Parts of a new song.
public enum BandPart: Int, CaseIterable, Identifiable {
    case vocals, acoustic, electric, keys, bass, drums

    public var id: Int { rawValue }

    public var name: String {
        switch self {
        case .vocals: "Vocals"
        case .acoustic: "Acoustic Guitars"
        case .electric: "Electric Guitars"
        case .keys: "Keys / Organ"
        case .bass: "Bass"
        case .drums: "Drums"
        }
    }

    /// Red, green and blue as 0xRRGGBB.
    public var color: UInt32 {
        switch self {
        case .vocals: 0xE8D45F
        case .acoustic: 0xE9A3C6
        case .electric: 0xB3CC52
        case .keys: 0x55CFD6
        case .bass: 0x7FA2F2
        case .drums: 0xB9C1CB
        }
    }
}

/// A steady tempo in 4/4: what the engine's click plays until songs, with
/// their tempo maps, can be opened.
public struct Meter: Equatable {
    public static let beatsPerBar = 4
    public var bpm: Double

    public init(bpm: Double = 120) {
        self.bpm = bpm
    }

    /// Beats from the start of the song, whole on each click.
    public func beats(atFrame frame: Double, sampleRate: Double) -> Double {
        frame * bpm / (60 * sampleRate)
    }
}

/// A bar and beat as musicians count them, from 1.
public struct SongPosition: Equatable, CustomStringConvertible {
    public var bar: Int
    public var beat: Int

    public init(beats: Double) {
        // A click a rounding error away has been reached.
        let whole = Int((max(0, beats) + 1e-6).rounded(.down))
        bar = whole / Meter.beatsPerBar + 1
        beat = whole % Meter.beatsPerBar + 1
    }

    public var description: String { "\(bar) · \(beat)" }
}
