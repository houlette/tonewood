import Foundation

/// What the cursor has hold of, or would if the button were pressed.
public struct Grip: Equatable {
    public enum Handle: Equatable {
        case move, start, end, fadeIn, fadeOut, level
    }

    public var handle: Handle
    public var block: RecordingBlock

    /// What a drag would do.
    public var hint: String {
        switch handle {
        case .move: "Drag to move"
        case .start, .end: "Drag to trim"
        case .fadeIn, .fadeOut: "Drag to fade"
        case .level: "Drag up or down for its volume"
        }
    }
}

/// How recordings are changed. Frames are those of the layout.
enum Shape: Equatable {
    case move(from: Double, to: Double)
    case start(Double), end(Double), fadeIn(Double), fadeOut(Double)
    /// Of the first recording; the others change as much.
    case level(centiDb: Int)
    case split(Double)
    case remove

    func label(for name: String) -> String {
        switch self {
        case .move: "Moved \(name)"
        case .start, .end: "Trimmed \(name)"
        case .fadeIn, .fadeOut: "Fade of \(name)"
        case .level: "Volume of \(name)"
        case .split: "Split \(name)"
        case .remove: "Took out \(name)"
        }
    }

    /// As `tonewood_song_shape` reads it.
    var json: String {
        let frame = { (at: Double) in UInt64(max(0, at).rounded()) }
        return switch self {
        case .move(let from, let to): #"{"move":{"from":\#(frame(from)),"to":\#(frame(to))}}"#
        case .start(let at): #"{"start":\#(frame(at))}"#
        case .end(let at): #"{"end":\#(frame(at))}"#
        case .fadeIn(let frames): #"{"fade_in":\#(frame(frames))}"#
        case .fadeOut(let frames): #"{"fade_out":\#(frame(frames))}"#
        case .level(let centiDb): #"{"gain":\#(centiDb)}"#
        case .split(let at): #"{"split":\#(frame(at))}"#
        case .remove: #""remove""#
        }
    }
}

/// A drag under way: what it began with, and what letting go would do.
struct Shaping: Equatable {
    var grip: Grip
    var shape: Shape?
    /// With Escape, until the button is up.
    var givenUp = false
}

extension Timeline {
    /// Of a block, from each side, for its edges.
    static let edge = 10.0
    /// Above and below the middle, for the volume.
    static let middle = 5.0

    /// The middle of the waveform in a block that is `tall`, from its top.
    static func middle(ofBlock tall: Double) -> Double {
        let name = min(tall, nameHeight)
        return name + (tall - name) / 2
    }

    /// What there is to take hold of at a point, over lanes as `background`
    /// draws them.
    func grip(
        atX x: Double, y: Double, parts: [BandPart], blocks: [RecordingBlock], page: TimelinePage,
        open: [BandPart.ID: OpenLanes] = [:]
    ) -> Grip? {
        guard x >= 0, x < width, y >= 0, y < height,
            let row = TimelineRow.all(parts, open: open, height: height).last(where: { $0.top <= y })
        else { return nil }
        let (top, tall) = (y - row.top - Self.blockInset, row.height - 2 * Self.blockInset)
        guard top >= 0, top < tall else { return nil }
        // The last lies on top.
        let under = blocks.last { block in
            block.row == row.id && x >= self.x(ofBar: block.from) && x < self.x(ofBar: block.to)
        }
        guard let block = under else { return nil }
        let (left, right) = (self.x(ofBar: block.from), self.x(ofBar: block.to))
        // Some of a short one is left to move it by.
        let edge = min(Self.edge, (right - left) / 4)
        // A lane is too low for it to be as tall as in a part.
        let corner = top < (block.inLane == nil ? Self.nameHeight : tall / 2)
        let handle: Grip.Handle =
            if x < left + edge, block.start >= page.start {
                corner ? .fadeIn : .start
            } else if x >= right - edge, block.end <= page.end {
                corner ? .fadeOut : .end
            } else if abs(top - Self.middle(ofBlock: tall)) < Self.middle, tall > 2 * Self.nameHeight {
                .level
            } else {
                .move
            }
        return Grip(handle: handle, block: block)
    }
}

extension Timeline {
    /// Where to show what `grip` has hold of: left, top, width and height.
    public func mark(
        of grip: Grip, in rows: [TimelineRow]
    ) -> (x: Double, y: Double, width: Double, height: Double)? {
        guard let row = rows.first(where: { $0.id == grip.block.row }) else { return nil }
        let (top, tall) = (row.top + Self.blockInset, max(0, row.height - 2 * Self.blockInset - 1))
        let (left, right) = (x(ofBar: grip.block.from), x(ofBar: grip.block.to))
        let (from, to) = (max(0, left), min(width, right))
        guard from < to else { return nil }
        let edge = min(Self.edge, (right - left) / 4)
        let corner = grip.block.inLane == nil ? min(tall, Self.nameHeight) : tall / 2
        return switch grip.handle {
        case .move: nil
        case .start: (from, top, 3, tall)
        case .end: (to - 3, top, 3, tall)
        case .fadeIn: (from, top, edge, corner)
        case .fadeOut: (to - edge, top, edge, corner)
        case .level: (from, top + Self.middle(ofBlock: tall) - 1, to - from, 2)
        }
    }
}

extension RecordingBlock {
    /// The volume of its first recording.
    var centiDb: Int { clips.first?.centiDb ?? 0 }

    /// How it would look, on `page`.
    func shaped(_ shape: Shape, on page: TimelinePage) -> RecordingBlock {
        var block = self
        for index in clips.indices {
            var clip = clips[index]
            switch shape {
            case .move(let from, let to):
                let by = max(to - from, -start)
                clip.start += by
                clip.end += by
            case .start(let at):
                let new = min(max(at, clip.start - clip.source / clip.speed, 0), clip.end)
                clip.source += (new - clip.start) * clip.speed
                clip.start = new
            case .end(let at):
                clip.end = max(min(at, clip.start + (clip.frames - clip.source) / clip.speed), clip.start)
            case .fadeIn(let frames): clip.fadeIn = min(max(0, frames), clip.end - clip.start - clip.fadeOut)
            case .fadeOut(let frames): clip.fadeOut = min(max(0, frames), clip.end - clip.start - clip.fadeIn)
            case .level, .split, .remove: break
            }
            block.clips[index] = clip
        }
        block.from = page.bar(ofFrame: block.start)
        block.to = page.bar(ofFrame: block.end)
        return block
    }
}

extension AppModel {
    public static let volumes = -24.0...12.0
    /// Points up for one dB.
    private static let pointsPerDb = 4.0

    /// What the cursor would take hold of there. None while recording.
    public func grip(atX x: Double, y: Double, on timeline: Timeline) -> Grip? {
        guard recording == .off, let page = shownPage else { return nil }
        return timeline.grip(atX: x, y: y, parts: parts, blocks: recordings, page: page, open: openLanes)
    }

    /// The button is held and the cursor has gone from one point to another.
    /// It snaps to the beat unless it moves `freely`.
    public func drag(
        _ grip: Grip, from: (x: Double, y: Double), to: (x: Double, y: Double), on timeline: Timeline,
        freely: Bool = false
    ) {
        guard recording == .off, let page = shownPage else { return giveUp() }
        guard shaping?.givenUp != true else { return }
        // It stays what it was when it was taken hold of.
        let grip = shaping?.grip ?? grip
        let block = grip.block
        let edge = { (bar: Double) -> Double in
            let bar = bar + timeline.bar(atX: to.x) - timeline.bar(atX: from.x)
            return page.frame(atBar: freely ? bar : self.beat(near: bar))
        }
        let pointer = page.frame(atBar: timeline.bar(atX: to.x))
        let shape: Shape
        switch grip.handle {
        case .move:
            // From beat to beat, so that it stays as far off it as it was played.
            let held = timeline.bar(atX: from.x)
            let start = freely ? held : beat(near: held)
            shape = .move(from: page.frame(atBar: start), to: edge(start))
        case .start: shape = .start(edge(block.from))
        case .end: shape = .end(edge(block.to))
        case .fadeIn: shape = .fadeIn(max(0, pointer - block.start))
        case .fadeOut: shape = .fadeOut(max(0, block.end - pointer))
        case .level:
            let level = Double(block.centiDb) / 100 + (from.y - to.y) / Self.pointsPerDb
            let step = (min(max(level, Self.volumes.lowerBound), Self.volumes.upperBound) * 2).rounded() / 2
            shape = .level(centiDb: Int((step * 100).rounded()))
        }
        guard shaping?.shape != shape else { return }
        let old = shaping?.shape ?? .level(centiDb: block.centiDb)
        shaping = Shaping(grip: grip, shape: shape)
        if case .level = shape {
            // Heard as it moves.
            guard shape != old else { return }
            guard self.shape(block, shape, gesture: "volume \(block.id)") else { return shaping = nil }
        } else {
            showRecordings()
        }
    }

    /// The button is up.
    public func letGo() {
        guard let shaping else { return }
        self.shaping = nil
        defer { showRecordings() }
        guard let shape = shaping.shape, !shaping.givenUp else { return }
        switch shape {
        case .level: endDrag()
        case .move(let from, let to) where from == to: break
        default: self.shape(shaping.grip.block, shape)
        }
    }

    /// Has it as it was before the drag, whatever the cursor does until the
    /// button is up.
    func giveUp() {
        guard let given = shaping, !given.givenUp else { return }
        shaping?.givenUp = true
        if case .level(let centiDb) = given.shape {
            endDrag()
            let was = given.grip.block.centiDb
            if centiDb != was, recording == .off { shape(given.grip.block, .level(centiDb: was)) }
        }
        showRecordings()
    }

    /// Beside the cursor during a drag.
    public var dragText: String? {
        guard let shaping, !shaping.givenUp, let shape = shaping.shape else { return nil }
        let seconds = { (frames: Double) in
            String(format: "%.2f s", max(0, frames) / SongFile.layoutRate)
        }
        return switch shape {
        case .level(let centiDb): BandPart.text(ofLevel: Double(centiDb) / 100)
        case .fadeIn(let frames): "Fade in \(seconds(frames))"
        case .fadeOut(let frames): "Fade out \(seconds(frames))"
        case .move, .start, .end: "Option: not to the beat"
        case .split, .remove: nil
        }
    }

    /// What a drag has hold of, as it looks now.
    public var held: Grip? {
        guard let shaping, !shaping.givenUp else { return nil }
        let block = recordings.first {
            $0.id == shaping.grip.block.id && $0.row == shaping.grip.block.row
        }
        return Grip(handle: shaping.grip.handle, block: block ?? shaping.grip.block)
    }

    // MARK: The recording at the playhead

    /// Of the selected part.
    public var recordingHere: RecordingBlock? { here?.block }

    private var here: (block: RecordingBlock, page: TimelinePage, bar: Double)? {
        guard song != nil, let page = pageHere else { return nil }
        let frame = page.frame(atBar: playhead)
        // The first frame of one that begins just there is in it.
        let block = blocks(on: page).last { block in
            block.row == .part(part.id) && block.start <= frame + 2 && block.end > frame + 2
        }
        return block.map { ($0, page, playhead) }
    }

    /// What `Cmd+K` and the keyboard do to it.
    public enum Nudge: Equatable, CaseIterable {
        case split, startHere, endHere, fadeInToHere, fadeOutFromHere, earlier, later, louder, softer, takeOut
    }

    public func nudge(_ nudge: Nudge) {
        guard notRecording() else { return }
        guard let (block, page, bar) = here else {
            return tell("There is no recording of \(part.name) at the playhead.")
        }
        let frame = page.frame(atBar: bar)
        let beat = page.frame(atBar: bar.rounded(.down) + 1 / Double(max(1, beatsHere)))
            - page.frame(atBar: bar.rounded(.down))
        let volume = { (by: Int) in
            let range = Int(Self.volumes.lowerBound * 100)...Int(Self.volumes.upperBound * 100)
            return Shape.level(centiDb: min(max(block.centiDb + by, range.lowerBound), range.upperBound))
        }
        switch nudge {
        case .split: shape(block, .split(frame))
        case .startHere: shape(block, .start(frame))
        case .endHere: shape(block, .end(frame))
        case .fadeInToHere: shape(block, .fadeIn(frame - block.start))
        case .fadeOutFromHere: shape(block, .fadeOut(block.end - frame))
        case .earlier: shape(block, .move(from: frame + beat, to: frame))
        case .later: shape(block, .move(from: frame, to: frame + beat))
        case .louder: shape(block, volume(100))
        case .softer: shape(block, volume(-100))
        case .takeOut: shape(block, .remove)
        }
    }

    /// Cuts a recording at a point of the timeline, to the nearest beat.
    public func split(_ block: RecordingBlock, atX x: Double, on timeline: Timeline) {
        guard let page = shownPage else { return }
        shape(block, .split(page.frame(atBar: beat(near: timeline.bar(atX: x)))))
    }

    /// Its take stays in the song, and in the lanes below.
    public func takeOut(_ block: RecordingBlock) { shape(block, .remove) }

    @discardableResult
    private func shape(_ block: RecordingBlock, _ shape: Shape, gesture: String? = nil) -> Bool {
        change { $0.shape(block.clips.map(\.id), shape, name: block.title, gesture: gesture) }
    }
}
