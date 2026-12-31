import Foundation

/// How a section is played: how long, in which time and how fast.
struct SectionFeel: Equatable {
    /// All of its bars, with an odd last one.
    var bars: Int
    /// Its own, if it is not the song's.
    var time: Song.TimeSignature?
    /// Of its last bar, if it is not like the others.
    var lastBar: Song.TimeSignature?
    /// Its own tempo in thousandths, if it is not the song's.
    var tempo: Int?
    /// Over how many bars it slows down at the end.
    var slowing: Int?

    /// Where it slows down to: three quarters of the tempo.
    static let slowed = 0.75
    static let tempos = 20_000...400_000

    init(bars: Int) { self.bars = bars }

    /// Nil if the song file says something that can't be said here, such as
    /// a tempo that goes up and down.
    init?(_ section: Song.Section, in song: Song) {
        time = section.timeSignature
        let bar = (time ?? song.timeSignature).barTicks
        let signatures = section.signatures ?? []
        let regular = signatures.first?.tick ?? section.lengthTicks
        guard signatures.count < 2 else { return nil }
        // One that was cut short by a change of time counts as whole.
        bars = max(1, (regular + bar - 1) / bar)
        if let last = signatures.first {
            let last = Song.TimeSignature(beats: last.beats, unit: last.unit)
            guard section.lengthTicks - regular == last.barTicks else { return nil }
            lastBar = last
            bars += 1
        }

        let points = section.tempo ?? []
        guard let first = points.first else { return }
        guard first.tick == 0 else { return nil }
        tempo = first.milliBpm == song.tempoMilliBpm ? nil : first.milliBpm
        if points.count == 1 { return }
        // It holds its tempo first, unless it slows down all along.
        let (from, to) = (points[points.count - 2], points[points.count - 1])
        guard points.count == 2 || (points.count == 3 && first.bend == nil && from.milliBpm == first.milliBpm),
            from.bend == 0, to.tick == section.lengthTicks, to.milliBpm == Self.slow(first.milliBpm)
        else { return nil }
        slowing = (1...bars).first { start(ofLast: $0, in: song) == from.tick }
        if slowing == nil { return nil }
    }

    private static func slow(_ milliBpm: Int) -> Int {
        max(tempos.lowerBound, Int((Double(milliBpm) * slowed).rounded()))
    }

    /// The tick its last few bars start at.
    private func start(ofLast count: Int, in song: Song) -> Int {
        let regular = bars - (lastBar == nil ? 0 : 1)
        return min(regular, bars - count) * (time ?? song.timeSignature).barTicks
    }

    func ticks(in song: Song) -> Int { start(ofLast: 0, in: song) + (lastBar?.barTicks ?? 0) }

    /// What makes `section` like this, where it is not.
    func operations(for section: Song.Section, in song: Song) -> [[String: Any]] {
        let id = section.id
        let ticks = ticks(in: song)
        var operations: [[String: Any]] = []
        let set = { (signatures: [[String: Any]]) in
            operations.append(["set_section_signatures": ["section": id, "changes": signatures] as [String: Any]])
        }
        let play = { (points: [[String: Any]]) in
            operations.append(["set_section_tempo": ["section": id, "points": points] as [String: Any]])
        }
        // Out of the way while the length changes.
        if section.signatures?.isEmpty == false { set([]) }
        if section.tempo?.isEmpty == false { play([]) }
        if time != section.timeSignature {
            let new: Any = time.map { [$0.beats, $0.unit] } ?? NSNull()
            operations.append(
                ["set_section_time_signature": ["section": id, "time_signature": new] as [String: Any]])
        }
        if ticks != section.lengthTicks {
            operations.append(["set_section_length": ["section": id, "length_ticks": ticks]])
        }
        if let lastBar {
            set([["tick": start(ofLast: 1, in: song), "beats": lastBar.beats, "unit": lastBar.unit]])
        }
        let steady = tempo ?? song.tempoMilliBpm
        if let slowing = slowing.map({ min($0, bars) }) {
            let start = start(ofLast: slowing, in: song)
            var points: [[String: Any]] = [["tick": start, "milli_bpm": steady, "bend": 0]]
            if start > 0 { points.insert(["tick": 0, "milli_bpm": steady], at: 0) }
            play(points + [["tick": ticks, "milli_bpm": Self.slow(steady)]])
        } else if let tempo {
            play([["tick": 0, "milli_bpm": tempo]])
        }
        return operations
    }
}

extension AppModel {
    /// What a section's last bar, or all of them, can be counted in.
    public static let times: [Song.TimeSignature] = [
        .init(beats: 2, unit: 4), .init(beats: 3, unit: 4), .init(beats: 4, unit: 4), .init(beats: 5, unit: 4),
        .init(beats: 6, unit: 4), .init(beats: 6, unit: 8), .init(beats: 7, unit: 8), .init(beats: 12, unit: 8),
    ]
    /// Over how many bars a section can slow down.
    public static let slowings = [1, 2, 4]

    private func stored(_ section: SongSection) -> Song.Section? {
        song?.sections.first { $0.id == section.id }
    }

    func feel(of section: SongSection) -> SectionFeel? {
        guard let song, let stored = stored(section) else { return nil }
        return SectionFeel(stored, in: song)
    }

    public func time(of section: SongSection) -> Song.TimeSignature? { stored(section)?.timeSignature }
    public func lastBar(of section: SongSection) -> Song.TimeSignature? { feel(of: section)?.lastBar }
    public func slowing(of section: SongSection) -> Int? { feel(of: section)?.slowing }
    public func hasOwnTempo(_ section: SongSection) -> Bool { feel(of: section)?.tempo != nil }

    /// As it is typed, whether it is the section's own or the song's.
    public func tempo(of section: SongSection) -> String {
        Song.tempo(stored(section)?.tempo?.first?.milliBpm ?? song?.tempoMilliBpm ?? 120_000)
    }

    /// What sets it apart from the rest of the song, such as "94 bpm, slows".
    public func details(of section: SongSection) -> String {
        guard song != nil else { return "" }
        guard let feel = feel(of: section) else { return "its own tempo" }
        var details: [String] = []
        if let time = feel.time, time != song?.timeSignature { details.append("\(time)") }
        if let last = feel.lastBar { details.append("last bar \(last)") }
        if let tempo = feel.tempo { details.append("\(Song.tempo(tempo)) bpm") }
        if feel.slowing != nil { details.append("slows down") }
        return details.joined(separator: ", ")
    }

    /// Nil for the song's.
    public func setTime(_ time: Song.TimeSignature?, of section: SongSection) {
        change(section, "\(section.name) time changed") {
            $0.time = time == song?.timeSignature ? nil : time
            // The same as the others now.
            if $0.lastBar == time ?? song?.timeSignature { $0.lastBar = nil }
        }
    }

    /// Nil for one like the others.
    public func setLastBar(_ time: Song.TimeSignature?, of section: SongSection) {
        guard section.bars > 1 || time == nil else {
            return tell("\(section.name) is only one bar. Change its time instead.")
        }
        change(section, "\(section.name) last bar changed") {
            $0.lastBar = time == ($0.time ?? song?.timeSignature) ? nil : time
        }
    }

    /// Takes a tempo as typed, or nil for the song's.
    public func setTempo(_ typed: String?, of section: SongSection) {
        var tempo: Int?
        if let typed {
            guard let number = Self.tempo(typed) else { return tell("A tempo is a number from 20 to 400.") }
            tempo = number == song?.tempoMilliBpm ? nil : number
        }
        change(section, "\(section.name) tempo changed") { $0.tempo = tempo }
    }

    /// So much faster than the song, in beats a minute.
    public func setTempo(faster by: Int, of section: SongSection) {
        guard let song else { return }
        let range = SectionFeel.tempos
        let tempo = min(max(song.tempoMilliBpm + by * 1000, range.lowerBound), range.upperBound)
        setTempo(Song.tempo(tempo), of: section)
    }

    /// Over its last few bars; nil has it keep its tempo.
    public func setSlowing(_ bars: Int?, of section: SongSection) {
        change(section, "\(section.name) ending changed") { $0.slowing = bars.map { min($0, section.bars) } }
    }

    func setBarCount(_ bars: Int, of section: SongSection) {
        change(section, "\(section.name) length changed") {
            $0.bars = bars
            // One bar can't be unlike itself.
            if bars == 1 { $0.lastBar = nil }
            $0.slowing = $0.slowing.map { min($0, bars) }
        }
    }

    private func change(_ section: SongSection, _ label: String, _ how: (inout SectionFeel) -> Void) {
        guard let song, let stored = stored(section) else { return }
        guard var feel = SectionFeel(stored, in: song) else {
            return tell("The tempo of \(section.name) is more than can be changed here.")
        }
        let old = feel
        how(&feel)
        guard feel != old else { return }
        let recorded = recordings.isEmpty ? 0 : song.clips.count
        guard arrange(.feel(label: label, feel.operations(for: stored, in: song))) else { return }
        if recorded > 0, feel.tempo != old.tempo || feel.slowing != old.slowing {
            tell("Recordings keep the speed they were played at. Only the click and the bars have changed.")
        }
    }

    /// Those with a tempo of their own stay as far from the song's as they
    /// are, and those that slow down start from the new one.
    func tempoOperations(_ milliBpm: Int) -> [[String: Any]] {
        guard var new = song else { return [] }
        let old = new
        new.tempoMilliBpm = milliBpm
        let set: [String: Any] = ["set_tempo": ["milli_bpm": milliBpm]]
        return [set] + old.sections.flatMap { section -> [[String: Any]] in
            guard section.tempo?.isEmpty == false, var feel = SectionFeel(section, in: old) else { return [] }
            let range = SectionFeel.tempos
            feel.tempo = feel.tempo.map {
                min(max($0 + milliBpm - old.tempoMilliBpm, range.lowerBound), range.upperBound)
            }
            return feel.operations(for: section, in: new)
        }
    }
}
