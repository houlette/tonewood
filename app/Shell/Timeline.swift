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

/// The lanes of the Band Parts over a page of bars. The page turns when the
/// playhead reaches its end.
public struct Timeline: Equatable {
    public static let barsPerPage = 12
    /// Between a block of recordings and the edges of its lane.
    public static let blockInset = 3.0
    /// The strip along the top of a block, for its name.
    public static let nameHeight = 17.0

    public var width: Double
    public var height: Double

    public init(width: Double, height: Double) {
        self.width = width
        self.height = height
    }

    /// The first bar, from 0, of the page `position` is on.
    public static func firstBar(at position: SongPosition) -> Int {
        max(0, position.bar - 1) / barsPerPage * barsPerPage
    }

    /// Every bar is as wide as the next, whatever its length.
    public func x(of place: SongPlace, firstBar: Int) -> Double {
        let bars = Double(place.position.bar - 1 - firstBar) + place.barPart
        return bars / Double(Self.barsPerPage) * width
    }

    /// Everything behind the playhead, back to front. `beatsInBars`, `page` and
    /// `blocks` are for the bars shown.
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
        let bar = width / Double(Self.barsPerPage)
        for (index, beats) in beatsInBars.prefix(Self.barsPerPage).enumerated() {
            for beat in 0..<max(1, beats) {
                let strength: Float = beat == 0 ? 0.14 : 0.04
                let x = (bar * (Double(index) + Double(beat) / Double(max(1, beats)))).rounded()
                quads.append(Quad(x: x, y: 0, width: 1, height: height, color: rgba(0xFFF4E6, strength)))
            }
        }
        guard let page else { return quads }
        for block in blocks {
            guard let index = parts.firstIndex(where: { $0.id == block.part }) else { continue }
            draw(block, color: parts[index].color, top: lane * Double(index), lane: lane, page, waveforms, &quads)
        }
        return quads
    }

    private func draw(
        _ block: RecordingBlock, color: UInt32, top: Double, lane: Double, _ page: TimelinePage,
        _ waveforms: [UInt64: Waveform], _ quads: inout [Quad]
    ) {
        let (left, right) = ((block.from * width).rounded(), (block.to * width).rounded())
        let (y, wide) = (top + Self.blockInset, max(2, right - left))
        let tall = max(0, lane - 2 * Self.blockInset - 1)
        let name = min(tall, Self.nameHeight)
        // Amber warns, like everywhere.
        let edge = rgba(block.problem == nil ? color : 0xF7BD27, 1)
        quads.append(Quad(x: left, y: y, width: wide, height: tall, color: rgba(0x181512, 1)))
        quads.append(Quad(x: left, y: y, width: wide, height: tall, color: edge * SIMD4(1, 1, 1, 0.14)))
        quads.append(Quad(x: left, y: y, width: wide, height: name, color: rgba(0x15100D, 1)))

        let (half, middle) = ((tall - name) / 2 - 1, y + name + (tall - name) / 2)
        if half > 0 {
            var from = page.frame(at: left / width)
            for column in Int(left)..<max(Int(left), Int(min(right, width))) {
                let to = page.frame(at: Double(column + 1) / width)
                defer { from = to }
                guard let range = block.range(from: from, to: to, waveforms: waveforms) else { continue }
                let (above, below) = (Double(range.y) * half, Double(-range.x) * half)
                quads.append(
                    Quad(
                        x: Double(column), y: middle - max(0.5, above), width: 1,
                        height: max(0.5, above) + max(0.5, below), color: rgba(color, 0.9)))
            }
        }

        quads.append(Quad(x: left, y: y, width: wide, height: 1, color: edge))
        quads.append(Quad(x: left, y: y + tall - 1, width: wide, height: 1, color: edge))
        // No edge where it goes on beyond the page.
        if block.from > 0 { quads.append(Quad(x: left, y: y, width: 1, height: tall, color: edge)) }
        if block.to < 1 { quads.append(Quad(x: left + wide - 1, y: y, width: 1, height: tall, color: edge)) }
    }

    /// Not rounded, so that it moves evenly at a slow tempo.
    public func playhead(at place: SongPlace, firstBar: Int) -> Quad {
        let at = x(of: place, firstBar: firstBar)
        return Quad(x: max(0, at - 1), y: 0, width: 2, height: height, color: rgba(0xFFF4E6, 1))
    }
}

/// A colour given as 0xRRGGBB.
public func rgba(_ rgb: UInt32, _ opacity: Float) -> SIMD4<Float> {
    let part = { (shift: UInt32) in Float(rgb >> shift & 0xFF) / 255 }
    return SIMD4(part(16), part(8), part(0), opacity)
}
