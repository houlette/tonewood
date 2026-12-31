import Foundation

/// The room a song's parts stand in. The names are the engine's.
public enum StudioRoom: String, CaseIterable, Identifiable {
    case barn, booth, plate

    public var id: Self { self }

    public var title: String {
        switch self {
        case .barn: "Wood barn"
        case .booth: "Tight dry booth"
        case .plate: "Warm vocal plate"
        }
    }
}

/// A step across the stage.
public enum StageStep: CaseIterable {
    case left, right, closer, back

    /// In percent.
    static let size = 5.0
}

extension BandPart {
    static let pans = -100.0...100.0
    static let distances = 0.0...100.0

    public var panText: String {
        let percent = Int(pan.rounded())
        return percent == 0 ? "Centre" : "\(percent < 0 ? "Left" : "Right") \(abs(percent))"
    }

    public var distanceText: String {
        let percent = Int(distance.rounded())
        return percent == 0 ? "at the front" : "\(percent)% back"
    }

    public var placeText: String { "\(panText), \(distanceText)" }
}

/// The stage as it is drawn: left to right is the pan, and the further up, the
/// further back in the room.
public struct StageFloor {
    public struct Box: Equatable {
        public var x: Double
        public var y: Double
        public var width: Double
        public var height: Double

        public var midX: Double { x + width / 2 }
        public var midY: Double { y + height / 2 }

        func touches(_ other: Box, gap: Double) -> Bool {
            x < other.x + other.width + gap && other.x < x + width + gap && y < other.y + other.height + gap
                && other.y < y + height + gap
        }
    }

    public struct Label: Equatable {
        public var box: Box
        /// Too far from its marker to be known as its own without a line.
        public var isFar: Bool
    }

    public var width: Double
    public var height: Double

    public init(width: Double, height: Double) {
        (self.width, self.height) = (width, height)
    }

    /// How much of the width goes from the middle to one side, and of the height
    /// from the front to the back.
    private static let (side, depth, front) = (0.42, 0.7, 0.84)
    /// Along the top and bottom, for the words there.
    private static let margin = 24.0

    public func x(ofPan pan: Double) -> Double { (0.5 + pan / 100 * Self.side) * width }
    public func y(ofDistance distance: Double) -> Double { (Self.front - distance / 100 * Self.depth) * height }

    /// What moving a marker so far changes, in percent.
    public func change(x: Double, y: Double) -> (pan: Double, distance: Double) {
        (x / max(1, width * Self.side) * 100, -y / max(1, height * Self.depth) * 100)
    }

    /// The louder, the bigger.
    public static func size(ofLevel level: Double) -> Double {
        let (low, high) = (BandPart.levels.lowerBound, BandPart.levels.upperBound)
        return 18 + (min(max(level, low), high) - low) / (high - low) * 26
    }

    public func marker(of part: BandPart) -> Box {
        let size = Self.size(ofLevel: part.level)
        return Box(
            x: x(ofPan: part.pan) - size / 2, y: y(ofDistance: part.distance) - size / 2, width: size, height: size)
    }

    /// Where the parts' names go: beside their markers if they can, and never
    /// over a marker or another name as long as there is room.
    public func labels(of parts: [BandPart], widths: [Double], height: Double) -> [Label] {
        var taken = parts.map(marker)
        return zip(parts, widths).map { part, width in
            let marker = marker(of: part)
            let (x, y) = (marker.midX, marker.midY)
            func fits(_ box: Box) -> Bool {
                box.x >= 4 && box.x + box.width <= self.width - 4 && box.y >= Self.margin
                    && box.y + box.height <= self.height - Self.margin
                    && !taken.contains { $0.touches(box, gap: 2) }
            }
            for gap in stride(from: 4.0, to: max(self.width, self.height), by: 8) {
                let away = marker.width / 2 + gap
                let spot = [
                    (x + away, y - height / 2), (x - away - width, y - height / 2),
                    (x - width / 2, y - away - height), (x - width / 2, y + away),
                    (x + away, y - away - height), (x - away - width, y - away - height),
                    (x + away, y + away), (x - away - width, y + away),
                ].map { Box(x: $0.0, y: $0.1, width: width, height: height) }.first(where: fits)
                if let spot {
                    taken.append(spot)
                    return Label(box: spot, isFar: gap > 4)
                }
            }
            return Label(box: Box(x: x + marker.width, y: y, width: width, height: height), isFar: false)
        }
    }
}

/// How the end of the song fades to silence.
public struct SongFade: Equatable {
    /// The engine's names.
    public enum Shape: String, CaseIterable, Identifiable {
        case smooth = "exponential"
        case straight = "linear"

        public var id: Self { self }

        public var title: String { self == .smooth ? "Smooth" : "Straight" }

        public var help: String {
            self == .smooth ? "Gets quieter evenly to the ear" : "Stays loud for longer and goes at the end"
        }

        /// How loud it is `x` of the way through, both from 0 to 1.
        public func gain(at x: Double) -> Double {
            self == .smooth ? (pow(10, -3 * x) - 0.001) / 0.999 : 1 - x
        }
    }

    /// `nil` if a song file says something other than whole bars up to the end.
    public var bars: Int?
    public var shape: Shape

    /// How many bars can be chosen.
    public static let lengths = [2, 4, 8, 16]
    static let usual = 8
}

extension Song {
    /// The bars of these sections one after another, each in ticks.
    func barTicks(ofSections ids: [UInt64]) -> [Int] {
        ids.compactMap { id in sections.first { $0.id == id } }.flatMap { section in
            let changes = section.signatures ?? []
            var bars: [Int] = []
            var tick = 0
            while tick < section.lengthTicks {
                let now = changes.last { $0.tick <= tick }.map { TimeSignature(beats: $0.beats, unit: $0.unit) }
                let bar = (now ?? section.timeSignature ?? timeSignature).barTicks
                // A change of time cuts a bar short, as the section's end does.
                let next = changes.first { $0.tick > tick }?.tick ?? section.lengthTicks
                bars.append(max(1, min(bar, next - tick)))
                tick += bars[bars.count - 1]
            }
            return bars
        }
    }
}

extension AppModel {
    // MARK: The stage

    /// The song's room; `nil` for one that this version does not know.
    public var room: StudioRoom? {
        guard let name = song?.studioRoom else { return .barn }
        return StudioRoom(rawValue: name)
    }

    public func setRoom(_ room: StudioRoom) {
        guard room != self.room else { return }
        edit(.room(room))
    }

    /// Whether any part is far enough back for the room to be heard.
    public var hearsRoom: Bool { parts.contains { $0.distance > 0 } }

    /// Puts a part somewhere on the stage, as far as that goes. `holdLevel` says
    /// when it is held.
    public func place(_ part: BandPart, pan: Double, distance: Double) {
        let within = { (value: Double, range: ClosedRange<Double>) in
            min(max(value.rounded(), range.lowerBound), range.upperBound)
        }
        let (pan, distance) = (within(pan, BandPart.pans), within(distance, BandPart.distances))
        guard pan != part.pan || distance != part.distance else { return }
        rest()
        edit(.place(part, pan: Int(pan) * 10, distance: Int(distance) * 10))
    }

    public func move(_ part: BandPart, _ step: StageStep) {
        switch step {
        case .left: place(part, pan: part.pan - StageStep.size, distance: part.distance)
        case .right: place(part, pan: part.pan + StageStep.size, distance: part.distance)
        case .closer: place(part, pan: part.pan, distance: part.distance - StageStep.size)
        case .back: place(part, pan: part.pan, distance: part.distance + StageStep.size)
        }
    }

    // MARK: The song's fade-out

    /// The fade-out of the arrangement in use.
    public var fade: SongFade? {
        guard let song, let fade = arrangement?.fadeOut else { return nil }
        var (bars, ticks) = (0, 0)
        for bar in song.barTicks(ofSections: sections.map(\.id)).reversed() where ticks < fade.startTicksBeforeEnd {
            (bars, ticks) = (bars + 1, ticks + bar)
        }
        let whole = ticks == fade.startTicksBeforeEnd && fade.endTicksBeforeEnd == 0 && bars > 0
        // What the engine does with a shape it does not know.
        return SongFade(bars: whole ? bars : nil, shape: SongFade.Shape(rawValue: fade.shape) ?? .straight)
    }

    /// Fades the last bars of the song out, or with `nil` no longer.
    public func setFade(bars: Int?) {
        guard let song, let arrangement else { return tell("Open a song first.") }
        guard let bars else {
            if arrangement.fadeOut != nil { edit(.fadeOut(arrangement.id, nil)) }
            return
        }
        let all = song.barTicks(ofSections: sections.map(\.id))
        guard !all.isEmpty else { return tell("Add a section in Write first: the fade ends where the last one does.") }
        guard bars != fade?.bars else { return }
        edit(
            .fadeOut(
                arrangement.id,
                Song.FadeOut(
                    startTicksBeforeEnd: all.suffix(max(1, bars)).reduce(0, +), endTicksBeforeEnd: 0,
                    shape: arrangement.fadeOut?.shape ?? SongFade.Shape.smooth.rawValue)))
    }

    public func setFade(shape: SongFade.Shape) {
        guard let arrangement, var fade = arrangement.fadeOut, fade.shape != shape.rawValue else { return }
        fade.shape = shape.rawValue
        edit(.fadeOut(arrangement.id, fade))
    }

    /// As many bars as are usual, or none if there is a fade-out.
    func toggleFade() {
        let had = fade != nil
        setFade(bars: had ? nil : SongFade.usual)
        if had, fade == nil { tell("The song does not fade out any more.") }
        if !had, let bars = fade?.bars { tell("The last \(bars == 1 ? "bar fades" : "\(bars) bars fade") out.") }
    }
}
