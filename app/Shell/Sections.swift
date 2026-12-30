import Foundation

/// Words, and the chord that changes on the first of them.
public struct Cell: Decodable, Equatable {
    /// How many bars into the song, and parts of one.
    public var at: Double
    /// As it is fingered with the song's capo.
    public var chord: String?
    public var words: String

    public init(at: Double, chord: String? = nil, words: String = "") {
        (self.at, self.chord, self.words) = (at, chord, words)
    }

    var isEmpty: Bool { chord == nil && words.isEmpty }
}

/// A line of the song sheet.
public struct Phrase: Decodable, Equatable {
    public var cells: [Cell]

    public init(cells: [Cell]) { self.cells = cells }

    /// Those that say something.
    public var shown: [Cell] { cells.filter { !$0.isEmpty } }

    /// As much as can be read at once from across the room, in letters.
    private static let lettersAtOnce = 34

    /// Broken where a chord changes if it is too long for that.
    var screens: [[Cell]] {
        let letters = { (cell: Cell) in max(cell.words.count, (cell.chord?.count ?? 0) + 1) }
        let all = shown.map(letters).reduce(0, +)
        let each = Double(all) / (Double(all) / Double(Self.lettersAtOnce)).rounded(.up)
        var screens: [[Cell]] = []
        var room = 0.0
        for cell in shown {
            // Whichever is nearer to an even share.
            if screens.isEmpty || Double(letters(cell)) / 2 > room {
                screens.append([])
                room = each
            }
            screens[screens.count - 1].append(cell)
            room -= Double(letters(cell))
        }
        return screens
    }
}

/// What the player reads from across the room.
public struct Prompt: Equatable {
    public var now: [Cell]
    /// Which of those is being played, if it has come to them.
    public var current: Int?
    public var next: [Cell]

    /// At `bars` into the song. The words before the first ones stay up until
    /// the next begin; nil if there are none at all.
    static func at(_ bars: Double, in sections: [SongSection]) -> Prompt? {
        let phrases = sections.flatMap(\.phrases).flatMap(\.screens)
        guard !phrases.isEmpty else { return nil }
        // A beat's first frame may be reckoned just before it.
        let bars = bars + 1e-3
        let index = phrases.lastIndex { $0[0].at <= bars }
        let now = phrases[index ?? 0]
        let next = index.map { $0 + 1 } ?? 1
        return Prompt(
            now: now, current: index.flatMap { _ in now.lastIndex { $0.at <= bars } },
            next: phrases.indices.contains(next) ? phrases[next] : [])
    }
}

/// What a new section can be.
public enum SectionKind: String, CaseIterable, Identifiable {
    case intro = "Intro"
    case verse = "Verse"
    case chorus = "Chorus"
    case bridge = "Bridge"
    case turnaround = "Turnaround"
    case outro = "Outro"

    public var id: Self { self }

    var bars: Int {
        switch self {
        case .verse, .chorus, .bridge: 8
        case .intro, .outro: 4
        case .turnaround: 2
        }
    }

    /// The next one in a song with sections of these `names`.
    func name(after names: [String]) -> String {
        let numbered = self == .verse || self == .chorus
        let first = numbered ? "\(rawValue) 1" : rawValue
        guard names.contains(where: { $0 == first || $0 == rawValue }) else { return first }
        var number = 2
        while names.contains("\(rawValue) \(number)") { number += 1 }
        return "\(rawValue) \(number)"
    }
}

/// A change to which sections there are, in the active arrangement.
enum SectionEdit: Equatable {
    case add(name: String, ticks: Int, at: Int)
    case move(SongSection, to: Int)
    case duplicate(SongSection)
    case delete(SongSection)
    case length(SongSection, ticks: Int)
    /// Another arrangement, which begins as a copy of this one.
    case addArrangement(name: String, id: UInt64)
    case switchTo(Song.Named)
    case deleteArrangement(Song.Named)

    var label: String {
        switch self {
        case .add(let name, _, _): "Added \(name.brief)"
        case .move(let section, _): "Moved \(section.name.brief)"
        case .duplicate(let section): "Duplicated \(section.name.brief)"
        case .delete(let section): "Deleted \(section.name.brief)"
        case .length(let section, _): "\(section.name.brief) length changed"
        case .addArrangement(let name, _): "Added arrangement \(name.brief)"
        case .switchTo(let to): "Switched to arrangement \(to.name.brief)"
        case .deleteArrangement(let gone): "Deleted arrangement \(gone.name.brief)"
        }
    }

    func operations(in arrangement: UInt64) -> [[String: Any]] {
        switch self {
        case .add(let name, let ticks, let index):
            [
                [
                    "add_section": [
                        "arrangement": arrangement, "index": UInt64(index), "name": name,
                        "length_ticks": UInt64(ticks),
                    ] as [String: Any]
                ]
            ]
        case .move(let section, let index):
            [["move_section": ["arrangement": arrangement, "section": section.id, "to_index": UInt64(index)]]]
        case .duplicate(let section):
            [["duplicate_section": ["arrangement": arrangement, "section": section.id]]]
        case .delete(let section):
            [["delete_section": ["arrangement": arrangement, "section": section.id]]]
        case .length(let section, let ticks):
            [["set_section_length": ["section": section.id, "length_ticks": UInt64(ticks)]]]
        case .addArrangement(let name, let id):
            [
                ["add_arrangement": ["name": name, "copy_of": arrangement] as [String: Any]],
                ["set_active_arrangement": ["arrangement": id]],
            ]
        case .switchTo(let to): [["set_active_arrangement": ["arrangement": to.id]]]
        case .deleteArrangement(let gone): [["delete_arrangement": ["arrangement": gone.id]]]
        }
    }
}

extension String {
    /// The engine takes no longer names for changes.
    fileprivate var brief: String { utf8.count > 100 ? "a section" : self }
}

extension Song {
    static let ticksPerQuarter = 960

    /// How long a section would be with this many bars. The ones added or
    /// taken away are like its last.
    func ticks(of section: Section, bars: Int, instead of: Int) -> Int {
        let last = section.signatures?.last.map { TimeSignature(beats: $0.beats, unit: $0.unit) }
        return section.lengthTicks + (bars - of) * (last ?? section.timeSignature ?? timeSignature).barTicks
    }
}

extension Song.TimeSignature {
    var barTicks: Int { beats * Song.ticksPerQuarter * 4 / max(1, unit) }
}

extension AppModel {
    /// How long a section can be made.
    public static let sectionBars = 1...64
    public static let capos = 0...11

    /// At the end of the song, over what may be recorded there.
    public func add(_ kind: SectionKind) {
        guard let song else { return tell("Open a song first.") }
        let name = kind.name(after: song.sections.map(\.name))
        arrange(.add(name: name, ticks: kind.bars * song.timeSignature.barTicks, at: sections.count))
    }

    public func move(_ section: SongSection, by places: Int) {
        guard let index = sections.firstIndex(where: { $0.id == section.id }) else { return }
        move(section, to: index + places)
    }

    /// To where another one is, which makes way.
    public func move(_ id: SongSection.ID, to other: SongSection.ID) {
        guard let section = sections.first(where: { $0.id == id }),
            let index = sections.firstIndex(where: { $0.id == other })
        else { return }
        move(section, to: index)
    }

    private func move(_ section: SongSection, to index: Int) {
        guard sections.indices.contains(index), sections[index].id != section.id else { return }
        arrange(.move(section, to: index))
    }

    public func duplicate(_ section: SongSection) { arrange(.duplicate(section)) }

    /// Its recordings stay in the song's folder.
    public func delete(_ section: SongSection) { arrange(.delete(section)) }

    public func setBars(_ bars: Int, of section: SongSection) {
        guard bars != section.bars, Self.sectionBars.contains(bars),
            let song, let stored = song.sections.first(where: { $0.id == section.id })
        else { return }
        arrange(.length(section, ticks: song.ticks(of: stored, bars: bars, instead: section.bars)))
    }

    public func rename(_ section: SongSection, to name: String) {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard name != section.name else { return }
        guard !name.isEmpty else { return tell("A section needs a name.") }
        edit(.renameSection(section.id, name))
    }

    /// Whether they were taken; if not, it has been said why.
    @discardableResult public func setWords(_ text: String, of section: SongSection) -> Bool {
        guard text != section.words else { return true }
        return change { $0.setWords(text, of: section) }
    }

    public var capo: Int { song?.capo ?? 0 }

    public func setCapo(_ fret: Int) {
        guard fret != capo, Self.capos.contains(fret) else { return }
        edit(.capo(fret))
    }

    public var arrangements: [Song.Named] { song?.arrangements ?? [] }

    public var arrangement: Song.Named? { arrangements.first { $0.id == song?.activeArrangement } }

    /// A copy of the one in use, to change without losing it.
    public func addArrangement() {
        guard song != nil, let id = nextID else { return tell("Open a song first.") }
        let names = arrangements.map(\.name)
        let letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZ".map(String.init)
        let name = letters.dropFirst().first { !names.contains($0) } ?? "\(names.count + 1)"
        if arrange(.addArrangement(name: name, id: id)) {
            tell("This is arrangement \(name) now. What you do to its sections leaves the others as they are.")
        }
    }

    public func use(_ other: Song.Named) {
        guard other.id != song?.activeArrangement else { return }
        arrange(.switchTo(other))
    }

    /// The one after it, or the first.
    public func useNextArrangement() {
        guard arrangements.count > 1, let now = arrangements.firstIndex(where: { $0.id == song?.activeArrangement })
        else { return tell("There is only one arrangement.") }
        let next = arrangements[(now + 1) % arrangements.count]
        use(next)
        if arrangement?.id == next.id { tell("Arrangement \(next.name)") }
    }

    public func deleteArrangement() {
        guard arrangements.count > 1, let arrangement else { return tell("There is only one arrangement.") }
        arrange(.deleteArrangement(arrangement))
    }

    @discardableResult private func arrange(_ edit: SectionEdit) -> Bool {
        guard let arrangement = song?.activeArrangement else {
            tell("Open a song first.")
            return false
        }
        guard change({ $0.arrange(edit, in: arrangement) }) else { return false }
        // Other bars may be there now.
        if stretch != nil { forgetBars() }
        return true
    }
}
