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

/// A Band Part of the open song, or of a new one.
public struct BandPart: Equatable, Identifiable {
    public var id: UInt64
    public var name: String
    /// Red, green and blue as 0xRRGGBB.
    public var color: UInt32
    public var muted = false
    public var solo = false
    /// In dB; 0 leaves the part as it was recorded.
    public var level = 0.0
    /// In percent, from -100 for left to 100 for right.
    public var pan = 0.0
    /// In percent, from 0 for the front to 100 for the back of the room.
    public var distance = 0.0
    /// Another part is solo and this one is not.
    public var silencedBySolo = false

    /// What the level's slider covers. A song can hold others.
    public static let levels = -24.0...6.0
    static let levelStep = 0.5

    public var isSilent: Bool { muted || silencedBySolo }

    /// Why it sounds different from how it was recorded and mixed, if it does.
    public var soloOrMute: String? {
        if muted { return "Muted" }
        if silencedBySolo { return "Silent: another part is solo" }
        return solo ? "Solo" : nil
    }

    /// Whether it is named after something played on a keyboard.
    public var isForKeys: Bool {
        let name = name.lowercased()
        return ["key", "organ", "piano", "synth"].contains { name.contains($0) }
    }

    public var levelText: String { Self.text(ofLevel: level) }

    static func text(ofLevel level: Double) -> String {
        let tenths = Int((level * 10).rounded())
        return "\(tenths > 0 ? "+" : tenths < 0 ? "−" : "")\(abs(tenths) / 10).\(abs(tenths) % 10) dB"
    }

    /// The engine takes no longer names for changes.
    var shortName: String { name.utf8.count > 100 ? "Part" : name }

    /// A song has at most eight.
    private static let colors: [UInt32] = [
        0xE8D45F, 0xE9A3C6, 0xB3CC52, 0x55CFD6, 0x7FA2F2, 0xB9C1CB, 0xC3A6F0, 0x7FD6A4,
    ]

    static func all(in parts: [Song.Part]) -> [BandPart] {
        let anySolo = parts.contains { $0.solo == true }
        return parts.enumerated().map { index, part in
            BandPart(
                id: part.id, name: part.name, color: colors[index % colors.count], muted: part.mute == true,
                solo: part.solo == true, level: Double(part.levelCentiDb) / 100,
                pan: Double(part.pan ?? 0) / 10, distance: Double(part.distance ?? 0) / 10,
                silencedBySolo: anySolo && part.solo != true)
        }
    }

    /// What every new song starts with.
    public static let ofNewSong = all(
        in: ["Vocals", "Acoustic Guitars", "Electric Guitars", "Keys / Organ", "Bass", "Drums"]
            .enumerated().map { Song.Part(id: UInt64($0) + 1, name: $1) })
}

/// A section where it lies in the song.
public struct SongSection: Decodable, Equatable, Identifiable {
    public var id: UInt64
    public var name: String
    /// The song's first is 1.
    public var firstBar: Int
    public var bars: Int
    /// Its words and chords, as they are typed.
    public var words = ""
    public var phrases: [Phrase] = []
}

/// A steady tempo in 4/4: what the engine's click plays while no song is open.
public struct Meter: Equatable {
    public static let beatsPerBar = 4
    public var bpm: Double

    public init(bpm: Double = 120) {
        self.bpm = bpm
    }

    public func place(atFrame frame: Double, sampleRate: Double) -> SongPlace {
        // A click a rounding error away has been reached.
        let beats = max(0, frame * bpm / (60 * sampleRate)) + 1e-6
        let whole = Int(beats)
        let bars = beats / Double(Self.beatsPerBar)
        return SongPlace(
            position: SongPosition(bar: whole / Self.beatsPerBar + 1, beat: whole % Self.beatsPerBar + 1),
            barPart: bars - bars.rounded(.down))
    }
}

/// A bar and beat as musicians count them, from 1.
public struct SongPosition: Equatable, CustomStringConvertible {
    public var bar: Int
    public var beat: Int

    public init(bar: Int, beat: Int) {
        self.bar = bar
        self.beat = beat
    }

    public var description: String { "\(bar) · \(beat)" }
}

/// A position, and how much of its bar has gone by, from 0 up to 1.
public struct SongPlace: Equatable {
    public var position: SongPosition
    public var barPart: Double

    /// Bars gone by since the start of the song.
    public var bars: Double { Double(position.bar - 1) + barPart }

    public init(position: SongPosition, barPart: Double) {
        self.position = position
        self.barPart = barPart
    }
}
