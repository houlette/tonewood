/// A filled rectangle, laid out as the Metal shader reads it.
public struct Quad: Equatable {
    /// Left, top, width and height in points from the top left.
    public var frame: SIMD4<Float>
    /// Red, green, blue and opacity, sRGB, not premultiplied.
    public var color: SIMD4<Float>

    public init(x: Double, y: Double, width: Double, height: Double, color: SIMD4<Float>) {
        frame = SIMD4(Float(x), Float(y), Float(width), Float(height))
        self.color = color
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

    /// Everything behind the playhead, back to front. `beatsInBars` starts with
    /// the first bar that shows, and `page` has all that do.
    func background(
        beatsInBars: [Int], parts: [BandPart], selected: BandPart.ID, page: TimelinePage? = nil,
        blocks: [RecordingBlock] = [], waveforms: [UInt64: Waveform] = [:]
    ) -> [Quad] {
        let lane = height / Double(max(1, parts.count))
        var quads: [Quad] = []
        for (index, part) in parts.enumerated() {
            let y = lane * Double(index)
            if part.id == selected {
                quads.append(Quad(x: 0, y: y, width: width, height: lane, color: rgba(part.color, 0.08)))
            }
            quads.append(Quad(x: 0, y: y + lane - 1, width: width, height: 1, color: rgba(0xFFF4E6, 0.1)))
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
            guard let index = parts.firstIndex(where: { $0.id == block.part }) else { continue }
            draw(block, of: parts[index], top: lane * Double(index), lane: lane, page, waveforms, &quads)
        }
        return quads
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
        let (y, wide) = (top + Self.blockInset, right - left)
        let tall = max(0, lane - 2 * Self.blockInset - 1)
        let name = min(tall, Self.nameHeight)
        // Amber warns, like everywhere.
        let edge = rgba(block.problem == nil ? color : 0xF7BD27, 1)
        quads.append(Quad(x: left, y: y, width: wide, height: tall, color: rgba(0x181512, 1)))
        quads.append(Quad(x: left, y: y, width: wide, height: tall, color: edge * SIMD4(1, 1, 1, 0.14)))
        quads.append(Quad(x: left, y: y, width: wide, height: name, color: rgba(0x15100D, 1)))

        let (half, middle) = ((tall - name) / 2 - 1, y + name + (tall - name) / 2)
        if half > 0 {
            let frame = { (column: Int) in page.frame(atBar: (Double(column) + scrolled) / barWidth) }
            var from = frame(Int(left))
            for column in Int(left)..<Int(right) {
                let to = frame(column + 1)
                defer { from = to }
                guard let range = block.range(from: from, to: to, waveforms: waveforms) else { continue }
                let (above, below) = (Double(range.y) * half, Double(-range.x) * half)
                quads.append(
                    Quad(
                        x: Double(column), y: middle - max(0.5, above), width: 1,
                        height: max(0.5, above) + max(0.5, below), color: rgba(color, strength)))
            }
        }

        quads.append(Quad(x: left, y: y, width: wide, height: 1, color: edge))
        quads.append(Quad(x: left, y: y + tall - 1, width: wide, height: 1, color: edge))
        // No edge where it goes on out of view.
        if from >= 0, block.start >= page.start {
            quads.append(Quad(x: left, y: y, width: 1, height: tall, color: edge))
        }
        if to <= width, block.end <= page.end {
            quads.append(Quad(x: right - 1, y: y, width: 1, height: tall, color: edge))
        }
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
