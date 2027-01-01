/// A rectangle, filled or only its edge, laid out as the Metal shader reads it.
public struct Quad: Equatable {
    /// Left, top, width and height in points from the top left.
    public var frame: SIMD4<Float>
    /// Red, green, blue and opacity, sRGB, not premultiplied.
    public var color: SIMD4<Float>
    /// The radius of its corners, and how thick its edge is, or 0 to fill it.
    public var shape: SIMD2<Float>

    public init(
        x: Double, y: Double, width: Double, height: Double, color: SIMD4<Float>, radius: Double = 0,
        edge: Double = 0
    ) {
        frame = SIMD4(Float(x), Float(y), Float(width), Float(height))
        self.color = color
        shape = SIMD2(Float(radius), Float(edge))
    }
}

/// The lanes of the Band Parts over some bars of the song, scrolled to `start`.
public struct Timeline: Equatable {
    public static let barsInView = 12
    /// How many bars show at least in part, when the first is cut off.
    public static let barsShown = barsInView + 1
    /// Between a block of recordings and the edges of its lane.
    public static let blockInset = 3.0
    /// The strip along the top of a block, for its name.
    public static let nameHeight = 17.0
    /// Of a block's corners.
    static let blockRadius = 5.0

    public var width: Double
    public var height: Double
    /// The bar at the left edge, from 0 and in parts of a bar.
    public var start: Double

    public init(width: Double, height: Double, start: Double = 0) {
        self.width = width
        self.height = height
        self.start = start
    }

    /// Every bar is as wide as the next, whatever its length.
    public var barWidth: Double { width / Double(Self.barsInView) }

    /// In whole points, so that waveforms keep their shape as they move.
    private var scrolled: Double { (start * barWidth).rounded() }

    /// Where a bar is, from 0 and in parts of a bar.
    public func x(ofBar bar: Double) -> Double { bar * barWidth - scrolled }

    /// Which bar is there, the other way round.
    public func bar(atX x: Double) -> Double { barWidth > 0 ? (x + scrolled) / barWidth : 0 }

    /// Everything behind the playhead, back to front. `beatsInBars` starts with
    /// the first bar that shows, and `page` has all that do.
    func background(
        beatsInBars: [Int], parts: [BandPart], selected: BandPart.ID, page: TimelinePage? = nil,
        blocks: [RecordingBlock] = [], notes: [NoteBlock] = [], waveforms: [UInt64: Waveform] = [:],
        open: [BandPart.ID: OpenLanes] = [:]
    ) -> [Quad] {
        let rows = TimelineRow.all(parts, open: open, height: height)
        var quads: [Quad] = []
        for row in rows {
            if case .part = row.id {
            } else {
                quads.append(Quad(x: 0, y: row.top, width: width, height: row.height, color: rgba(0x0D0B09, 0.5)))
            }
            if row.part.id == selected {
                quads.append(
                    Quad(x: 0, y: row.top, width: width, height: row.height, color: rgba(row.part.color, 0.08)))
            }
            quads.append(
                Quad(x: 0, y: row.top + row.height - 1, width: width, height: 1, color: rgba(0xFFF4E6, 0.1)))
        }
        for (index, beats) in beatsInBars.enumerated() {
            for beat in 0..<max(1, beats) {
                let strength: Float = beat == 0 ? 0.14 : 0.04
                let bar = Double(Int(start) + index) + Double(beat) / Double(max(1, beats))
                let x = x(ofBar: bar).rounded()
                guard x >= 0, x < width else { continue }
                quads.append(Quad(x: x, y: 0, width: 1, height: height, color: rgba(0xFFF4E6, strength)))
            }
        }
        guard let page else { return quads }
        for block in blocks {
            guard let row = rows.first(where: { $0.id == block.row }) else { continue }
            draw(block, of: row.part, top: row.top, lane: row.height, page, waveforms, &quads)
        }
        for block in notes {
            guard let row = rows.first(where: { $0.id == block.row }) else { continue }
            draw(block, of: row.part, top: row.top, lane: row.height, &quads)
        }
        return quads
    }

    /// The higher the key, the higher up; the block's name goes below them.
    private func draw(_ block: NoteBlock, of part: BandPart, top: Double, lane: Double, _ quads: inout [Quad]) {
        let (left, right) = (max(0, x(ofBar: block.from)), min(width, x(ofBar: block.to)))
        let tall = max(0, lane - 2 * Self.blockInset - 1)
        guard left < right, tall > 0 else { return }
        let y = top + Self.blockInset
        quads.append(Quad(x: left, y: y, width: right - left, height: tall, color: rgba(part.color, 0.14), radius: 4))
        // Never thicker than for an octave, or one note would fill the lane.
        let keys = max(12, block.keys.count)
        let room = tall > 2 * Self.nameHeight ? tall - Self.nameHeight : tall
        let step = room / Double(keys)
        let lowest = block.keys.lowerBound - (keys - block.keys.count) / 2
        for note in block.notes {
            let (from, to) = (max(left, x(ofBar: note.from)), min(right, x(ofBar: note.to)))
            guard from < right, to > left else { continue }
            quads.append(
                Quad(
                    x: from, y: y + room - step * Double(note.key - lowest + 1), width: max(2, to - from - 1),
                    height: max(1.5, step - 0.5), color: rgba(part.color, part.isSilent ? 0.27 : 0.9)))
        }
    }

    private func draw(
        _ block: RecordingBlock, of part: BandPart, top: Double, lane: Double, _ page: TimelinePage,
        _ waveforms: [UInt64: Waveform], _ quads: inout [Quad]
    ) {
        let color = part.color
        // What is not heard is faint.
        let strength: Float = part.isSilent ? 0.27 : 0.9
        let (from, to) = (x(ofBar: block.from).rounded(), x(ofBar: block.to).rounded())
        let (left, right) = (max(0, from), min(width, max(from + 2, to)))
        guard left < right else { return }
        // Where it goes on out of view it has no edge or round corners: they
        // are drawn, but out of view too.
        let beyond = Self.blockRadius + 1
        let outerLeft = from >= 0 && block.start >= page.start ? left : -beyond
        let outerRight = to <= width && block.end <= page.end ? right : width + beyond
        let (y, wide) = (top + Self.blockInset, outerRight - outerLeft)
        let tall = max(0, lane - 2 * Self.blockInset - 1)
        // A lane's own name is beside it.
        let name = block.title.isEmpty || block.inLane != nil ? 0 : min(tall, Self.nameHeight)
        // Amber warns, like everywhere.
        let edge = rgba(block.problem == nil ? color : 0xF7BD27, 1)
        let radius = min(Self.blockRadius, wide / 2, tall / 2)
        let box = { (height: Double, color: SIMD4<Float>, edge: Double) in
            Quad(x: outerLeft, y: y, width: wide, height: height, color: color, radius: radius, edge: edge)
        }
        quads.append(box(tall, rgba(0x181512, 1), 0))
        quads.append(box(tall, edge * SIMD4(1, 1, 1, 0.14), 0))
        if name > 0 { quads.append(box(name, rgba(0x15100D, 1), 0)) }
        // Only the top corners of the name's strip are round.
        if name > radius, name < tall {
            quads.append(
                Quad(x: outerLeft, y: y + radius, width: wide, height: name - radius, color: rgba(0x15100D, 1)))
        }

        let (half, middle) = ((tall - name) / 2 - 1, y + name + (tall - name) / 2)
        if half > 0 {
            let frame = { (column: Int) in page.frame(atBar: (Double(column) + scrolled) / barWidth) }
            var from = frame(Int(left))
            for column in Int(left)..<Int(right) {
                let to = frame(column + 1)
                defer { from = to }
                guard let range = block.range(from: from, to: to, waveforms: waveforms) else { continue }
                // The loudest would stick out of the bottom corners.
                let side = min(Double(column) + 0.5 - outerLeft, outerRight - Double(column) - 0.5)
                let inside = max(0, radius - side)
                let room = half + 1 - radius + (radius * radius - inside * inside).squareRoot()
                let (above, below) = (Double(range.y) * half, min(Double(-range.x) * half, room))
                quads.append(
                    Quad(
                        x: Double(column), y: middle - max(0.5, above), width: 1,
                        height: max(0.5, above) + max(0.5, below), color: rgba(color, strength)))
            }
        }

        quads.append(box(tall, edge, 1))
    }

    /// Nil out of view. Not rounded, so that it moves evenly at a slow tempo.
    public func playhead(at place: SongPlace) -> Quad? {
        let at = x(ofBar: place.bars)
        guard at >= 0, at < width else { return nil }
        return Quad(x: max(0, at - 1), y: 0, width: 2, height: height, color: rgba(0xFFF4E6, 1))
    }
}

/// A colour given as 0xRRGGBB.
public func rgba(_ rgb: UInt32, _ opacity: Float) -> SIMD4<Float> {
    let part = { (shift: UInt32) in Float(rgb >> shift & 0xFF) / 255 }
    return SIMD4(part(16), part(8), part(0), opacity)
}
