import Foundation

/// What a lane is in a stack of voices. The names are the song file's.
public enum Voice: String, CaseIterable, Identifiable {
    case lead, double, high, mid, low

    public var id: Self { self }

    public var title: String {
        switch self {
        case .lead: "Lead"
        case .double: "Double"
        case .high: "High harmony"
        case .mid: "Middle harmony"
        case .low: "Low harmony"
        }
    }
}

/// A lane inside a part: one voice of a stack, or one microphone of several.
public struct PartLane: Equatable, Identifiable {
    public var id: UInt64
    public var part: BandPart.ID
    public var name: String
    public var voice: Voice?
    /// How much of it there is, in percent; 100 leaves it as it was recorded.
    public var share: Double
    /// Within its part, in percent from -100 for left to 100 for right.
    public var pan: Double
    /// Whether a recording or notes are in it, in any arrangement.
    public var isEmpty: Bool

    public static let shares = 0.0...200.0
    static let shareStep = 5.0

    public var shareText: String { "\(Int(share.rounded()))%" }

    /// Where it is heard, in words.
    public var placeText: String {
        let percent = Int(abs(pan).rounded())
        return percent == 0 ? "Middle" : "\(percent)% \(pan < 0 ? "left" : "right")"
    }

    /// The engine takes no longer names for changes.
    var shortName: String { name.utf8.count > 60 ? "a lane" : name }

    static func all(of part: Song.Part, song: Song, layout: SongFile.Layout) -> [PartLane] {
        let used = Set(song.clips.compactMap(\.lane) + (song.noteClips ?? []).compactMap(\.lane))
        let pans = Dictionary(layout.lanes.map { ($0.id, $0.pan) }) { first, _ in first }
        return (part.lanes ?? []).map { lane in
            PartLane(
                id: lane.id, part: part.id, name: lane.name, voice: lane.voice.flatMap(Voice.init),
                share: Double(lane.blend) / 5, pan: Double(pans[lane.id] ?? 0) / 10,
                isEmpty: !used.contains(lane.id))
        }
    }
}

/// What shows under a part whose lanes are open.
struct OpenLanes: Equatable {
    var lanes: [PartLane]
    /// Whether some of what is in the part is in none of them.
    var hasLoose: Bool

    /// With a row to add lanes in.
    var rows: Int { lanes.count + (hasLoose ? 1 : 0) + 1 }
}

/// One row of the timeline, from the top down.
public struct TimelineRow: Equatable, Identifiable {
    public enum ID: Hashable {
        case part(UInt64), lane(UInt64)
        /// What is in a part but in none of its lanes.
        case loose(UInt64)
        /// Where lanes are added and blended.
        case tools(UInt64)
    }

    public var id: ID
    public var part: BandPart
    public var lane: PartLane?
    public var top: Double
    public var height: Double

    /// Of every row but those of parts.
    public static let laneHeight = 30.0
    /// The least that parts shrink to when lanes need the room. Without any
    /// open they always fit.
    static let partHeight = 36.0

    /// How tall all rows are where `available` shows at once.
    static func height(of parts: [BandPart], open: [BandPart.ID: OpenLanes], available: Double) -> Double {
        let lanes = Double(parts.compactMap { open[$0.id]?.rows }.reduce(0, +)) * laneHeight
        guard lanes > 0 else { return available }
        let each = min(partHeight, available / Double(max(1, parts.count)))
        return max(available, lanes + each * Double(parts.count))
    }

    /// Parts share evenly what their lanes leave of `height`.
    static func all(_ parts: [BandPart], open: [BandPart.ID: OpenLanes], height: Double) -> [TimelineRow] {
        let lanes = Double(parts.compactMap { open[$0.id]?.rows }.reduce(0, +)) * laneHeight
        let each = max(0, height - lanes) / Double(max(1, parts.count))
        var rows: [TimelineRow] = []
        var above = 0.0
        for (index, part) in parts.enumerated() {
            var top = each * Double(index) + above
            rows.append(TimelineRow(id: .part(part.id), part: part, top: top, height: each))
            guard let open = open[part.id] else { continue }
            top += each
            var ids = open.lanes.map { (ID.lane($0.id), Optional($0)) }
            if open.hasLoose { ids.append((.loose(part.id), nil)) }
            ids.append((.tools(part.id), nil))
            for (id, lane) in ids {
                rows.append(TimelineRow(id: id, part: part, lane: lane, top: top, height: laneHeight))
                top += laneHeight
            }
            above += Double(open.rows) * laneHeight
        }
        return rows
    }
}

/// A change to the lanes of a part.
enum LaneEdit {
    case add(name: String, voice: Voice?, to: BandPart, id: UInt64)
    case rename(PartLane, String)
    case voice(PartLane, Voice?)
    case share(PartLane, Double)
    /// Of two lanes, how much of the second, in percent.
    case balance(BandPart, PartLane, PartLane, Double)
    /// To a lane that is there, or with a name to a new one that gets the id.
    case move([Song.Clip], what: String, lane: UInt64?, name: String, adding: Bool)
    /// What is in it stays in its part.
    case remove(PartLane, [Song.Clip])

    var label: String {
        switch self {
        case .add(let name, _, let part, _): "Added \(name) to \(part.shortName)"
        case .rename: "Lane renamed"
        case .voice(let lane, let voice): "\(lane.shortName) is \(voice?.title.lowercased() ?? "no voice")"
        case .share(let lane, _): "\(lane.shortName) blend changed"
        case .balance(let part, _, _, _): "\(part.shortName) blend changed"
        case .move(_, let what, let lane, let name, _):
            lane == nil ? "Took \(what.brief) out of its lane" : "Moved \(what.brief) to \(name.brief)"
        case .remove(let lane, _): "Removed \(lane.shortName)"
        }
    }

    /// Edits in a row that move the same control are undone together.
    var gesture: String? {
        switch self {
        case .share(let lane, _): "share \(lane.id)"
        case .balance(let part, _, _, _): "balance \(part.id)"
        default: nil
        }
    }

    var operations: [[String: Any]] {
        switch self {
        case .add(let name, let voice, let part, let id):
            return [["add_lane": ["part": part.id, "name": name] as [String: Any]]]
                + (voice.map { [Self.voice(id, $0)] } ?? [])
        case .rename(let lane, let name): return [["rename_lane": ["lane": lane.id, "name": name] as [String: Any]]]
        case .voice(let lane, let voice): return [Self.voice(lane.id, voice)]
        case .share(let lane, let share): return [Self.blend(lane, share * 5)]
        case .balance(_, let one, let other, let part):
            return [Self.blend(one, 1000 - part * 10), Self.blend(other, part * 10)]
        case .move(let clips, _, let lane, let name, let adding):
            let part = clips.first?.part ?? 0
            return (adding ? [["add_lane": ["part": part, "name": name] as [String: Any]]] : [])
                + clips.compactMap { Self.move($0, to: lane) }
        case .remove(let lane, let clips):
            return clips.compactMap { Self.move($0, to: nil) } + [["remove_lane": ["lane": lane.id]]]
        }
    }

    private static func voice(_ lane: UInt64, _ voice: Voice?) -> [String: Any] {
        ["set_lane_voice": ["lane": lane, "voice": voice?.rawValue ?? NSNull()] as [String: Any]]
    }

    private static func blend(_ lane: PartLane, _ blend: Double) -> [String: Any] {
        ["set_blend": ["lane": lane.id, "blend": Int(blend.rounded())] as [String: Any]]
    }

    private static func move(_ clip: Song.Clip, to lane: UInt64?) -> [String: Any]? {
        guard let at = clip.at else { return nil }
        var place: [String: Any] = ["tick": at.tick]
        if let section = at.section { place["section"] = section }
        return [
            "move_clip": [
                "clip": clip.id, "part": clip.part, "lane": lane ?? NSNull(), "at": place,
            ] as [String: Any]
        ]
    }
}

extension String {
    /// The engine takes no longer names for changes.
    fileprivate var brief: String { utf8.count > 60 ? "a recording" : self }
}

/// Recordings of one take in a block, to be moved to a lane.
public struct LaneMove: Equatable, Identifiable {
    public var take: UInt64
    public var name: String
    /// Where they are; nil in none.
    public var lane: PartLane.ID?
    var clips: [UInt64]

    public var id: [UInt64] { [take, lane ?? 0] }
}

extension AppModel {
    public func lanes(of part: BandPart) -> [PartLane] {
        guard let song, let found = song.parts.first(where: { $0.id == part.id }) else { return [] }
        return PartLane.all(of: found, song: song, layout: layout)
    }

    public func showsLanes(of part: BandPart) -> Bool { song != nil && openParts.contains(part.id) }

    public func toggleLanes(of part: BandPart) {
        guard song != nil else { return tell("Open a song first.") }
        // What is held would be drawn elsewhere.
        giveUp()
        if openParts.remove(part.id) == nil { openParts.insert(part.id) }
        renamingLane = nil
        showRecordings()
    }

    /// What is open, by part.
    var openLanes: [BandPart.ID: OpenLanes] {
        guard let song, !openParts.isEmpty else { return [:] }
        return Dictionary(
            uniqueKeysWithValues: parts.filter { openParts.contains($0.id) }.map { part in
                let lanes = lanes(of: part)
                let loose = song.clips.contains { $0.part == part.id && $0.lane == nil }
                    || (song.noteClips ?? []).contains { $0.part == part.id && $0.lane == nil }
                return (part.id, OpenLanes(lanes: lanes, hasLoose: !lanes.isEmpty && loose))
            })
    }

    /// The timeline's rows, and how tall they are together, where `available`
    /// shows at once.
    public func rows(available: Double) -> [TimelineRow] {
        TimelineRow.all(parts, open: openLanes, height: height(available: available))
    }

    public func height(available: Double) -> Double {
        TimelineRow.height(of: parts, open: openLanes, available: available)
    }

    /// The lanes that can be added to a part with one click.
    public func laneIdeas(for part: BandPart) -> [(name: String, voice: Voice?)] {
        let name = part.name.lowercased()
        if ["voc", "voice", "sing", "harmon", "choir"].contains(where: name.contains) {
            return Voice.allCases.map { ($0.title, $0) }
        }
        if ["acoustic", "banjo", "mandolin", "ukulele", "fiddle"].contains(where: name.contains) {
            return [("Neck mic", nil), ("Body mic", nil), ("Pickup", nil)]
        }
        if ["electric", "bass"].contains(where: name.contains) { return [("Direct", nil), ("Amp", nil)] }
        if name.contains("drum") { return [("Kick", nil), ("Snare", nil), ("Overheads", nil), ("Room", nil)] }
        return [("Left", nil), ("Right", nil)]
    }

    private func free(_ name: String, in part: BandPart) -> String {
        let taken = lanes(of: part).map(\.name)
        guard taken.contains(name) else { return name }
        var number = 2
        while taken.contains("\(name) \(number)") { number += 1 }
        return "\(name) \(number)"
    }

    /// Adds an empty lane and shows it.
    public func addLane(_ name: String, voice: Voice? = nil, to part: BandPart) {
        guard song != nil, let id = nextID else { return tell("Open a song first.") }
        guard change({ $0.edit(.add(name: self.free(name, in: part), voice: voice, to: part, id: id)) }) else { return }
        openParts.insert(part.id)
        showRecordings()
    }

    public func rename(_ lane: PartLane, to name: String) {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard name != lane.name else { return }
        guard !name.isEmpty else { return tell("A lane needs a name.") }
        change { $0.edit(.rename(lane, name)) }
    }

    public func setVoice(_ voice: Voice?, of lane: PartLane) {
        guard voice != lane.voice else { return }
        change { $0.edit(.voice(lane, voice)) }
    }

    /// Takes where a slider was moved to, in percent. `holdLevel` says when it
    /// is held.
    public func moveShare(of lane: PartLane, to share: Double) {
        let new = moved(lane.share, to: share, in: PartLane.shares, by: PartLane.shareStep)
        guard new != lane.share else { return }
        rest()
        change { $0.edit(.share(lane, new)) }
    }

    /// Two lanes that are no voices, such as two microphones, which one slider
    /// blends.
    public func pair(in part: BandPart) -> (one: PartLane, other: PartLane)? {
        let lanes = lanes(of: part)
        guard lanes.count == 2, lanes.allSatisfy({ $0.voice == nil }) else { return nil }
        return (lanes[0], lanes[1])
    }

    /// How much of the second of a pair there is, in percent of both.
    public func balance(of part: BandPart) -> Double {
        guard let (one, other) = pair(in: part), one.share + other.share > 0 else { return 50 }
        return other.share / (one.share + other.share) * 100
    }

    public func moveBalance(of part: BandPart, to value: Double) {
        guard let (one, other) = pair(in: part) else { return }
        let old = balance(of: part)
        let new = moved(old, to: value, in: 0...100, by: 1)
        guard new != old else { return }
        rest()
        change { $0.edit(.balance(part, one, other, new)) }
    }

    /// Its recordings stay in the part.
    public func remove(_ lane: PartLane) {
        guard let song else { return }
        guard !(song.noteClips ?? []).contains(where: { $0.lane == lane.id }) else {
            return tell("\(lane.name) has notes, which only its own instrument plays. It can't be removed.")
        }
        change { $0.edit(.remove(lane, song.clips.filter { $0.lane == lane.id })) }
    }

    // MARK: Recordings in lanes

    /// What there is to move in a block, take by take.
    public func laneMoves(of block: RecordingBlock) -> [LaneMove] {
        var moves: [LaneMove] = []
        for clip in block.clips {
            if let index = moves.firstIndex(where: { $0.take == clip.take && $0.lane == clip.lane }) {
                moves[index].clips.append(clip.id)
            } else {
                let name = song?.takes.first { $0.id == clip.take }?.name ?? ""
                moves.append(LaneMove(take: clip.take, name: name, lane: clip.lane, clips: [clip.id]))
            }
        }
        return moves
    }

    /// Puts recordings into a lane of their part, or with nil into none.
    public func move(_ what: LaneMove, to lane: PartLane?) {
        guard lane?.id != what.lane else { return }
        let clips = clips(of: what)
        change { $0.edit(.move(clips, what: what.name, lane: lane?.id, name: lane?.name ?? "", adding: false)) }
    }

    /// Puts them into a lane made for them, which is called after them.
    public func moveToNewLane(_ what: LaneMove) {
        let clips = clips(of: what)
        guard let id = nextID, let part = parts.first(where: { $0.id == clips.first?.part }) else { return }
        let name = free(what.name, in: part)
        guard change({ $0.edit(.move(clips, what: what.name, lane: id, name: name, adding: true)) }) else { return }
        openParts.insert(part.id)
        showRecordings()
    }

    private func clips(of what: LaneMove) -> [Song.Clip] {
        song?.clips.filter { what.clips.contains($0.id) } ?? []
    }

    /// The recording of the selected part at the playhead, for `Cmd+K`.
    func moveRecordingHere(to lane: PartLane.ID) {
        guard notRecording() else { return }
        guard let lane = lanes(of: part).first(where: { $0.id == lane }) else { return }
        guard let block = recordingHere else {
            return tell("There is no recording of \(part.name) at the playhead.")
        }
        // Those that have a lane stay in it if another has none.
        let all = laneMoves(of: block)
        let loose = all.filter { $0.lane == nil }
        let moves = loose.isEmpty ? all.filter { $0.lane != lane.id } : loose
        guard let one = moves.first else { return tell("It is in \(lane.name) already.") }
        guard moves.count == 1 else {
            return tell("\(moves.count) recordings are at the playhead. Right-click them to move one.")
        }
        move(one, to: lane)
        if lanes(of: part).contains(where: { $0.id == lane.id && !$0.isEmpty }) {
            tell("\(one.name) is in \(lane.name) now.")
        }
    }

    /// The lane a take is heard in, if it is in one.
    func laneOf(take: UInt64) -> PartLane? {
        guard let clip = song?.clips.first(where: { $0.take == take && $0.lane != nil }),
            let part = parts.first(where: { $0.id == clip.part })
        else { return nil }
        return lanes(of: part).first { $0.id == clip.lane }
    }
}
