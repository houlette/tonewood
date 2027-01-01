/// Something Cmd+K can do. Only what works is listed.
public struct Command: Equatable, Identifiable {
    public enum Action: Equatable {
        case newSong, openSong, songSettings, undo, redo
        case go(Lens), playOrStop, record, retake, keepPlayed, typedKeys, toStart, reverb, setUp, setUpKeyboard, foldTone, edit(BandPart.ID)
        case mute(BandPart.ID, Bool), solo(BandPart.ID, Bool), louder(BandPart.ID), quieter(BandPart.ID)
        case step(BandPart.ID, StageStep), room(StudioRoom), fadeOut
        case section(SongSection.ID), choose(SongSection.ID), forgetBars, repeatBars, foldTakes, nextSection, previousSection, showPlayhead
        case addSection(SectionKind), duplicateSection(SongSection.ID), moveSection(SongSection.ID, Int)
        case announce(SectionCues)
        case words(SongSection.ID), slow(SongSection.ID), newArrangement, nextArrangement
        /// To the recording at the playhead.
        case nudge(AppModel.Nudge), toLane(PartLane.ID)
        case lanes(BandPart.ID)
        /// Of the part being edited.
        case showInstrument, instrument(InstrumentChange)
    }

    public var title: String
    /// The key that does the same.
    public var key = ""
    /// Other words it can be found by.
    public var words = ""
    public var action: Action
    /// Offered before anything is typed.
    public var isCommon = true

    /// A section may be called anything, even the same as another.
    public var id: String { "\(title) \(action)" }

    /// Those for a song with these parts and sections.
    /// `lanes` are those of the part being edited.
    public static func all(
        parts: [BandPart], sections: [SongSection] = [], arrangements: Int = 1, lanes: [PartLane] = []
    ) -> [Command] {
        let edits = parts.map {
            Command(title: "Edit \($0.name)", words: "open select", action: .edit($0.id), isCommon: false)
        }
        let mixes = parts.flatMap { part in
            [
                ("Mute \(part.name)", "silence off", Action.mute(part.id, true)),
                ("Unmute \(part.name)", "hear on", .mute(part.id, false)),
                ("Solo \(part.name)", "only alone hear just", .solo(part.id, true)),
                ("Stop soloing \(part.name)", "unsolo", .solo(part.id, false)),
                ("Turn up \(part.name)", "louder level volume raise", .louder(part.id)),
                ("Turn down \(part.name)", "quieter level volume lower", .quieter(part.id)),
                ("Move \(part.name) to the left", "pan stage", .step(part.id, .left)),
                ("Move \(part.name) to the right", "pan stage", .step(part.id, .right)),
                ("Move \(part.name) closer", "front forward dry distance stage", .step(part.id, .closer)),
                ("Move \(part.name) further back", "room reverb wet distance stage", .step(part.id, .back)),
                ("Show or hide the lanes of \(part.name)", "open layers voices mics stack", .lanes(part.id)),
            ].map { Command(title: $0, words: $1, action: $2, isCommon: false) }
        }
        let jumps = sections.map { section in
            let shared = sections.contains { $0.name == section.name && $0.id != section.id }
            return Command(
                title: "Go to \(section.name)" + (shared ? " at bar \(section.firstBar)" : ""),
                words: "jump section", action: .section(section.id), isCommon: false)
        }
        let punches = sections.map { section in
            let shared = sections.contains { $0.name == section.name && $0.id != section.id }
            return Command(
                title: "Record only \(section.name)" + (shared ? " at bar \(section.firstBar)" : ""),
                words: "punch in out choose bars replace fix", action: .choose(section.id), isCommon: false)
        }
        let changes = sections.enumerated().flatMap { index, section in
            let shared = sections.contains { $0.name == section.name && $0.id != section.id }
            let name = section.name + (shared ? " at bar \(section.firstBar)" : "")
            var found = [
                ("Write the words of \(name)", "lyrics chords edit change", Action.words(section.id)),
                ("Duplicate \(name)", "copy section again", .duplicateSection(section.id)),
                ("Slow down at the end of \(name), or no longer", "ritardando rit tempo ending", .slow(section.id)),
            ]
            if index > 0 {
                found.append(("Move \(name) earlier", "section reorder left before", .moveSection(section.id, -1)))
            }
            if index < sections.count - 1 {
                found.append(("Move \(name) later", "section reorder right after", .moveSection(section.id, 1)))
            }
            return found.map { Command(title: $0, words: $1, action: $2, isCommon: false) }
        }
        let kinds = SectionKind.allCases.map {
            Command(
                title: "Add \("AEIOU".contains($0.rawValue.first ?? " ") ? "an" : "a") \($0.rawValue.lowercased())",
                words: "new section", action: .addSection($0), isCommon: false)
        }
        let rooms = StudioRoom.allCases.map {
            Command(
                title: "Use the \($0.title.lowercased())", words: "studio room reverb space sound", action: .room($0),
                isCommon: false)
        }
        let others = arrangements > 1
            ? [
                Command(
                    title: "Switch to the next arrangement", words: "compare a b version", action: .nextArrangement,
                    isCommon: false)
            ] : []
        let moves = lanes.map {
            Command(
                title: "Move the recording to \($0.name)", words: "lane take clip voice mic", action: .toLane($0.id),
                isCommon: false)
        }
        return fixed + recording + moves + InstrumentChange.commands + kinds + rooms + others + jumps + changes + punches + edits + mixes
    }

    /// Of the part being edited, at the playhead.
    private static let recording: [Command] = [
        ("Split the recording here", "cut divide scissors", .split),
        ("Start the recording here", "trim cut beginning before", .startHere),
        ("End the recording here", "trim cut after", .endHere),
        ("Fade the recording in up to here", "fade", .fadeInToHere),
        ("Fade the recording out from here", "fade", .fadeOutFromHere),
        ("Move the recording a beat earlier", "left nudge before", .earlier),
        ("Move the recording a beat later", "right nudge after", .later),
        ("Turn up the recording", "louder clip gain volume", .louder),
        ("Turn down the recording", "quieter softer clip gain volume", .softer),
        ("Take the recording out", "delete remove set aside mute", .takeOut),
    ].map { Command(title: $0, words: $1 + " take clip", action: .nudge($2), isCommon: false) }

    private static let fixed: [Command] = [
        Command(title: "New song…", key: "⌘N", words: "create start blank", action: .newSong),
        Command(title: "Open a song…", key: "⌘O", words: "load file recent", action: .openSong),
        Command(
            title: "Change title, key or tempo", words: "song settings name bpm time signature rename",
            action: .songSettings),
        Command(title: "Undo", key: "⌘Z", words: "back revert", action: .undo),
        Command(title: "Redo", key: "⇧⌘Z", words: "again", action: .redo),
        Command(title: "Go to Write", key: "⌘1", words: "songbook lyrics chords sheet", action: .go(.write)),
        Command(title: "Go to Track", key: "⌘2", words: "perform teleprompter input level", action: .go(.track)),
        Command(title: "Go to Sculpt", key: "⌘3", words: "edit timeline tone", action: .go(.sculpt)),
        Command(title: "Go to Stage & Master", key: "⌘4", words: "mix pan faders loudness", action: .go(.stage)),
        Command(title: "Play or stop", key: "Space", words: "start pause", action: .playOrStop),
        Command(title: "Record a take", key: "R", words: "stop punch in mic", action: .record),
        Command(title: "Try again (retake)", key: "⇧R", words: "redo start over take", action: .retake),
        Command(
            title: "Keep what I just played", words: "capture spark retro idea save last", action: .keepPlayed),
        Command(
            title: "Play notes with the Mac's keyboard, or stop", key: "⇧⌘K",
            words: "musical typing computer laptop letters piano keys instrument midi", action: .typedKeys),
        Command(
            title: "Forget the chosen bars", key: "Esc", words: "punch clear range selection", action: .forgetBars,
            isCommon: false),
        Command(
            title: "Repeat the chosen bars while recording, or stop repeating",
            words: "loop cycle over and over passes takes", action: .repeatBars, isCommon: false),
        Command(
            title: "Try another arrangement", words: "new copy a b version snapshot sections", action: .newArrangement,
            isCommon: false),
        Command(title: "Go to the start", words: "rewind beginning top back", action: .toStart),
        Command(title: "Go to the next section", key: "⌥⌘→", words: "jump forward", action: .nextSection),
        Command(title: "Go to the previous section", key: "⌥⌘←", words: "jump back", action: .previousSection),
        Command(title: "Show the playhead", words: "timeline scroll back find", action: .showPlayhead),
        Command(title: "Turn headphone reverb on or off", words: "comfort", action: .reverb),
        Command(
            title: "Say each section's name before it starts", words: "voice spoken cue count announce headphones",
            action: .announce(.voice), isCommon: false),
        Command(
            title: "Chime before each section starts", words: "cue bell announce headphones", action: .announce(.chime),
            isCommon: false),
        Command(
            title: "Don't announce sections", words: "cue voice chime off silent headphones", action: .announce(.none),
            isCommon: false),
        Command(
            title: "Set up inputs and outputs", words: "interface speakers headphones motu audio device mic",
            action: .setUp),
        Command(
            title: "Set up a keyboard's buttons and knobs", words: "midi learn oxygen controller transport",
            action: .setUpKeyboard, isCommon: false),
        Command(
            title: "Add or remove the song fade-out", words: "ending fade out quieter", action: .fadeOut,
            isCommon: false),
        Command(title: "Fold or unfold Tone", words: "hide show strip", action: .foldTone),
        Command(title: "Fold or unfold takes", words: "hide show lanes collapse", action: .foldTakes),
        Command(
            title: "Choose or adjust the instrument", words: "organ piano synth drawbars sound keys show",
            action: .showInstrument, isCommon: false),
    ]

    /// The commands every typed word fits the start of a word of.
    public static func matching(_ query: String, in all: [Command]) -> [Command] {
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
    private let commands: [Command]

    public init(
        parts: [BandPart], sections: [SongSection] = [], arrangements: Int = 1, lanes: [PartLane] = []
    ) {
        commands = Command.all(parts: parts, sections: sections, arrangements: arrangements, lanes: lanes)
    }

    public var found: [Command] { Command.matching(query, in: commands) }
    public var chosen: Command? { found.indices.contains(index) ? found[index] : nil }

    /// Moves the choice, around the ends.
    public mutating func move(_ by: Int) {
        let count = found.count
        if count > 0 { index = ((index + by) % count + count) % count }
    }
}
