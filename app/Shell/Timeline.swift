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

    public var width: Double
    public var height: Double

    public init(width: Double, height: Double) {
        self.width = width
        self.height = height
    }

    /// The first bar, from 0, of the page `beats` is on.
    public static func firstBar(atBeats beats: Double) -> Int {
        let bar = SongPosition(beats: beats).bar - 1
        return bar / barsPerPage * barsPerPage
    }

    public func x(ofBeats beats: Double, firstBar: Int) -> Double {
        let bars = beats / Double(Meter.beatsPerBar) - Double(firstBar)
        return bars / Double(Self.barsPerPage) * width
    }

    /// Everything to draw with the playhead at `beats`, back to front.
    public func quads(beats: Double, selected: BandPart) -> [Quad] {
        let lane = height / Double(BandPart.allCases.count)
        var quads: [Quad] = []
        for part in BandPart.allCases {
            let y = lane * Double(part.rawValue)
            if part == selected {
                quads.append(Quad(x: 0, y: y, width: width, height: lane, color: rgba(part.color, 0.08)))
            }
            quads.append(Quad(x: 0, y: y + lane - 1, width: width, height: 1, color: rgba(0xFFF4E6, 0.1)))
        }
        for beat in 0..<Self.barsPerPage * Meter.beatsPerBar {
            let strength: Float = beat % Meter.beatsPerBar == 0 ? 0.14 : 0.04
            let x = self.x(ofBeats: Double(beat), firstBar: 0).rounded()
            quads.append(Quad(x: x, y: 0, width: 1, height: height, color: rgba(0xFFF4E6, strength)))
        }
        // Not rounded, so that it moves evenly at a slow tempo.
        let playhead = x(ofBeats: beats, firstBar: Self.firstBar(atBeats: beats))
        quads.append(Quad(x: max(0, playhead - 1), y: 0, width: 2, height: height, color: rgba(0xFFF4E6, 1)))
        return quads
    }
}

/// A colour given as 0xRRGGBB.
public func rgba(_ rgb: UInt32, _ opacity: Float) -> SIMD4<Float> {
    let part = { (shift: UInt32) in Float(rgb >> shift & 0xFF) / 255 }
    return SIMD4(part(16), part(8), part(0), opacity)
}
