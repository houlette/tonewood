import TonewoodShell

/// What tooltips in several places say. Every control has one, which also says
/// why it is disabled: see section 4 of .antigravity/rules.md.
extension AppModel {
    /// For what can't be changed during a take.
    func unlessRecording(_ help: String) -> String {
        recording == .off ? help : "Not while recording: stop first"
    }

    /// For what waits until the interface is open.
    func unlessConnecting(_ help: String) -> String {
        reopening ? "Still connecting to the interface" : help
    }

    func muteHelp(_ part: BandPart) -> String {
        (part.muted ? "Hear \(part.name) again" : "Silence \(part.name)") + shortcut("⇧⌘M", for: part)
    }

    func soloHelp(_ part: BandPart) -> String {
        (part.solo ? "Stop soloing \(part.name)" : "Hear only \(part.name) and other solo parts")
            + shortcut("⇧⌘S", for: part)
    }

    func levelHelp(_ part: BandPart) -> String {
        "How loud \(part.name) is" + shortcut("⌥⌘↑ or ⌥⌘↓", for: part)
    }

    /// The keys only work on the selected part.
    private func shortcut(_ keys: String, for part: BandPart) -> String {
        self.part.id == part.id ? " (\(keys))" : ""
    }
}

extension Lens {
    var help: String {
        let what =
            switch self {
            case .write: "the song's sections, chords and words"
            case .track: "words and levels to read from afar while you play"
            case .sculpt: "the timeline, the takes and how each part sounds"
            case .stage: "where each part stands, how loud it is and how the song ends"
            }
        return "\(title): \(what) (⌘\(rawValue))"
    }
}
