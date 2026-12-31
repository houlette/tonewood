import Foundation

/// The Mac's own keyboard, played like a piano's: the middle row of letters is
/// the white keys and the row above it the black ones.
public struct TypedKeys: Equatable {
    /// A key that plays a note.
    public struct Key: Equatable, Identifiable {
        /// What macOS calls the key in this place, whatever is printed on it.
        var code: UInt16
        /// What is printed on it on a US keyboard.
        public var label: String
        /// Semitones above the lowest.
        public var step: Int

        public var id: Int { step }
        public var isBlack: Bool { [1, 3, 6, 8, 10].contains(step % 12) }
    }

    /// From C up to the F an octave and a half above.
    public static let keys: [Key] = [
        (0, "A"), (13, "W"), (1, "S"), (14, "E"), (2, "D"), (3, "F"), (17, "T"), (5, "G"), (16, "Y"), (4, "H"),
        (32, "U"), (38, "J"), (40, "K"), (31, "O"), (37, "L"), (35, "P"), (41, ";"), (39, "'"),
    ].enumerated().map { Key(code: $1.0, label: $1.1, step: $0) }

    /// What the other keys do.
    enum Change {
        case lower, higher, softer, harder
    }

    private static let changes: [UInt16: Change] = [6: .lower, 7: .higher, 8: .softer, 9: .harder]
    private static let tab: UInt16 = 48

    static let octaves = 1...7
    static let velocities = 16...126
    private static let velocityStep = 10

    /// Of the lowest key; middle C is C4.
    public private(set) var octave = 4
    /// How hard the keys are struck, as MIDI counts it. They can't tell.
    public private(set) var velocity = 96
    /// The notes that are down, by the key that holds each.
    private var down: [UInt16: UInt8] = [:]
    public private(set) var sustains = false

    public init() {}

    public var canGoLower: Bool { octave > Self.octaves.lowerBound }
    public var canGoHigher: Bool { octave < Self.octaves.upperBound }
    public var canBeSofter: Bool { velocity > Self.velocities.lowerBound }
    public var canBeHarder: Bool { velocity < Self.velocities.upperBound }

    /// Whether the note that this key plays now is down.
    public func isDown(_ key: Key) -> Bool { down.values.contains(note(key.step)) }

    private func note(_ step: Int) -> UInt8 { UInt8(12 * (octave + 1) + step) }

    /// The MIDI to send for a key that was pressed: nothing if it only changes
    /// something here, nil if it is not one of these.
    mutating func press(_ code: UInt16) -> [UInt8]? {
        if let key = Self.keys.first(where: { $0.code == code }) {
            guard down[code] == nil else { return [] }
            let note = note(key.step)
            down[code] = note
            return [0x90, note, UInt8(velocity)]
        }
        if code == Self.tab {
            sustains = true
            return [0xB0, 64, 127]
        }
        guard let change = Self.changes[code] else { return nil }
        make(change)
        return []
    }

    /// Notes that are down stay as they are.
    mutating func make(_ change: Change) {
        switch change {
        case .lower: octave = max(octave - 1, Self.octaves.lowerBound)
        case .higher: octave = min(octave + 1, Self.octaves.upperBound)
        case .softer: velocity = max(velocity - Self.velocityStep, Self.velocities.lowerBound)
        case .harder: velocity = min(velocity + Self.velocityStep, Self.velocities.upperBound)
        }
    }

    /// The MIDI to send for a key that was let go.
    mutating func release(_ code: UInt16) -> [UInt8] {
        if code == Self.tab, sustains {
            sustains = false
            return [0xB0, 64, 0]
        }
        // From another octave, two keys may hold one note.
        guard let note = down.removeValue(forKey: code), !down.values.contains(note) else { return [] }
        return [0x80, note, 0]
    }

    /// The MIDI that lets go of everything.
    mutating func releaseAll() -> [UInt8] {
        let held: [UInt8] = Set(down.values).sorted().flatMap { note -> [UInt8] in [0x80, note, 0] }
        let pedal: [UInt8] = sustains ? [0xB0, 64, 0] : []
        down = [:]
        sustains = false
        return held + pedal
    }
}

extension AppModel {
    /// Starts or stops playing with the Mac's own keyboard. It starts on a part
    /// that has something to play.
    public func toggleTypedKeys() {
        palette = nil
        guard typedKeys == nil else {
            letGoOfTypedKeys()
            typedKeys = nil
            return
        }
        guard song != nil else { return tell("Open a song first, so that there is an instrument to play.") }
        playInstrument()
        typedKeys = TypedKeys()
    }

    /// Selects the part that notes are for.
    public func playInstrument() {
        if selectedPart != partForNotes { selectedPart = partForNotes }
    }

    /// Why typed notes are not heard, and whether another part would be.
    public var typedKeysProblem: (text: String, otherPart: BandPart?)? {
        guard isReady else { return ("Not connected to anything that sounds", nil) }
        if !part.isForKeys, song?.parts.first(where: { $0.id == part.id })?.instrument == nil {
            let other = parts.first { $0.id == partForNotes && $0.id != part.id }
            return ("\(part.name) has no instrument", other)
        }
        if part.isSilent { return (part.soloOrMute ?? "Muted", nil) }
        return nil
    }

    /// Handles a key while the Mac's keyboard plays, and returns whether it did.
    /// `code` says where the key is, and `typing` that a text field has the
    /// focus.
    public func pressTypedKey(_ code: UInt16, typing: Bool, repeated: Bool = false) -> Bool {
        guard !typing, palette == nil, !settingUp, let send = typedKeys?.press(code) else { return false }
        if !repeated { play(send) }
        return true
    }

    /// Whatever has the focus by now, so that no note hangs.
    public func releaseTypedKey(_ code: UInt16) {
        if let send = typedKeys?.release(code) { play(send) }
    }

    /// For when it is no longer told that keys are let go.
    public func letGoOfTypedKeys() {
        if let send = typedKeys?.releaseAll() { play(send) }
    }

    public func lowerTypedKeys() { typedKeys?.make(.lower) }
    public func raiseTypedKeys() { typedKeys?.make(.higher) }
    public func softenTypedKeys() { typedKeys?.make(.softer) }
    public func hardenTypedKeys() { typedKeys?.make(.harder) }

    private func play(_ bytes: [UInt8]) {
        if !bytes.isEmpty { engine?.playMIDI(bytes) }
    }
}
