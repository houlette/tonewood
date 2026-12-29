/// Something Cmd+K can do. Only what works is listed.
public struct Command: Equatable, Identifiable {
    public enum Action: Equatable {
        case go(Lens), playOrStop, toStart, reverb, setUp, foldTone, edit(BandPart)
    }

    public var title: String
    /// The key that does the same.
    public var key = ""
    /// Other words it can be found by.
    public var words = ""
    public var action: Action
    /// Offered before anything is typed.
    public var isCommon = true

    public var id: String { title }

    public static let all: [Command] = [
        Command(title: "Go to Write", key: "⌘1", words: "songbook lyrics chords sheet", action: .go(.write)),
        Command(title: "Go to Track", key: "⌘2", words: "perform teleprompter input level", action: .go(.track)),
        Command(title: "Go to Sculpt", key: "⌘3", words: "edit timeline tone", action: .go(.sculpt)),
        Command(title: "Go to Stage & Master", key: "⌘4", words: "mix pan faders loudness", action: .go(.stage)),
        Command(title: "Play or stop", key: "Space", words: "start pause", action: .playOrStop),
        Command(title: "Go to the start", words: "rewind beginning top back", action: .toStart),
        Command(title: "Turn headphone reverb on or off", words: "comfort", action: .reverb),
        Command(
            title: "Set up inputs and outputs", words: "interface speakers headphones motu audio device mic",
            action: .setUp),
        Command(title: "Fold or unfold Tone", words: "hide show strip", action: .foldTone),
    ] + BandPart.allCases.map {
        Command(title: "Edit \($0.name)", words: "open select", action: .edit($0), isCommon: false)
    }

    /// The commands every typed word fits the start of a word of.
    public static func matching(_ query: String) -> [Command] {
        let skipped: Set = ["the", "a", "my", "please", "to"]
        let typed = words(in: query).filter { !skipped.contains($0) }
        guard !typed.isEmpty else { return all.filter(\.isCommon) }
        return all.filter { command in
            let words = words(in: command.title + " " + command.words)
            return typed.allSatisfy { typed in
                // "guitar" finds "guitars" as it is; "drum kits" loses its s.
                let single = typed.count > 3 && typed.hasSuffix("s") ? String(typed.dropLast()) : typed
                return words.contains { $0.hasPrefix(typed) || $0.hasPrefix(single) }
            }
        }
    }

    private static func words(in text: String) -> [String] {
        text.lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init)
    }
}

/// The Cmd+K palette while it is open.
public struct Palette: Equatable {
    public var query = "" {
        didSet { if query != oldValue { index = 0 } }
    }
    public private(set) var index = 0

    public init() {}

    public var found: [Command] { Command.matching(query) }
    public var chosen: Command? { found.indices.contains(index) ? found[index] : nil }

    /// Moves the choice, around the ends.
    public mutating func move(_ by: Int) {
        let count = found.count
        if count > 0 { index = ((index + by) % count + count) % count }
    }
}
