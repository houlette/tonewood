import XCTest

@testable import TonewoodShell

final class LogicTests: XCTestCase {
    func testCommandsAreFoundByTheirWords() {
        let all = Command.all(parts: BandPart.ofNewSong)
        func titles(_ query: String) -> [String] { Command.matching(query, in: all).map(\.title) }
        XCTAssertEqual(titles("").count, all.filter(\.isCommon).count)
        XCTAssertEqual(titles("  please "), titles(""))
        XCTAssertEqual(titles("edit the drums"), ["Edit Drums"])
        XCTAssertEqual(titles("drum"), ["Edit Drums"])
        XCTAssertEqual(titles("organs"), ["Edit Keys / Organ"])
        XCTAssertEqual(titles("MOTU"), ["Set up inputs and outputs"])
        XCTAssertEqual(titles("lyrics"), ["Go to Write"])
        XCTAssertEqual(titles("bpm"), ["Change title, key or tempo"])
        XCTAssertEqual(titles("kazoo"), [])
        XCTAssertEqual(Set(all.map(\.id)).count, all.count)
    }

    func testThePaletteWrapsAndStartsOverWhenTyping() {
        var palette = Palette(parts: BandPart.ofNewSong)
        palette.move(-1)
        XCTAssertEqual(palette.chosen, palette.found.last)
        palette.move(1)
        XCTAssertEqual(palette.chosen, palette.found.first)
        palette.move(1)
        palette.query = "edit"
        XCTAssertEqual(palette.index, 0)
        palette.query = "kazoo"
        palette.move(1)
        XCTAssertNil(palette.chosen)
    }

    func testBarsAndBeatsTurnOnTheClick() {
        // At 97 BPM and 44.1 kHz clicks fall between frames; the engine plays
        // each on the next whole one.
        let meter = Meter(bpm: 97)
        let framesPerBeat = 60 * 44_100 / 97.0
        for beat in [1, 2, 3, 4, 5, 1_000, 100_000] {
            let click = (Double(beat) * framesPerBeat).rounded(.up)
            let at = meter.place(atFrame: click, sampleRate: 44_100).position
            let before = meter.place(atFrame: click - 1, sampleRate: 44_100).position
            XCTAssertEqual(at.bar, beat / 4 + 1)
            XCTAssertEqual(at.beat, beat % 4 + 1)
            XCTAssertNotEqual(at, before)
        }
        XCTAssertEqual(meter.place(atFrame: 0, sampleRate: 44_100).position.description, "1 · 1")
    }

    func testThePlayheadFollowsTheClockButNotForLong() {
        var transport = Transport(playing: true, frame: 48_000, hostTime: 1_000_000_000)
        XCTAssertEqual(transport.frame(at: 1_010_000_000), 48_480, accuracy: 0.01)
        XCTAssertEqual(transport.frame(at: 990_000_000), 47_520, accuracy: 0.01)
        XCTAssertEqual(transport.frame(at: 60_000_000_000), 72_000, accuracy: 0.01)
        XCTAssertEqual(Transport(playing: true).frame(at: 0), 0)
        transport.playing = true
        transport.waiting = true
        XCTAssertEqual(transport.frame(at: 1_500_000_000), 48_000, "ran on while the song was being read")
        transport.playing = false
        XCTAssertEqual(transport.frame(at: 1_010_000_000), 48_000)
    }

    func testTheTimelineTurnsItsPageAndKeepsInside() {
        func place(_ bar: Int, _ part: Double) -> SongPlace {
            SongPlace(position: SongPosition(bar: bar, beat: 1), barPart: part)
        }
        let timeline = Timeline(width: 1200, height: 600)
        XCTAssertEqual(Timeline.firstBar(at: SongPosition(bar: 12, beat: 4)), 0)
        XCTAssertEqual(Timeline.firstBar(at: SongPosition(bar: 13, beat: 1)), 12)
        XCTAssertEqual(timeline.x(of: place(6, 0.5), firstBar: 0), 550)
        XCTAssertEqual(timeline.x(of: place(13, 0), firstBar: 12), 0)
        let bars = [4, 4, 1, 6, 3, 4, 4, 4, 4, 4, 4, 32]
        for (bar, part) in [(1, 0), (4, 0.42), (12, 0.999), (13, 0), (251, 0.1)] {
            let quads = timeline.quads(
                place: place(bar, part), beatsInBars: bars, parts: BandPart.ofNewSong, selected: 5)
            XCTAssertEqual(quads.count, 6 + 1 + bars.reduce(0, +) + 1)
            for quad in quads {
                XCTAssertGreaterThanOrEqual(quad.frame.x, 0)
                XCTAssertGreaterThanOrEqual(quad.frame.y, 0)
                XCTAssertLessThanOrEqual(quad.frame.x + quad.frame.z, 1202)
                XCTAssertLessThanOrEqual(quad.frame.y + quad.frame.w, 600)
            }
            XCTAssertEqual(quads.last?.frame.w, 600, "the playhead is on top")
        }
        XCTAssertEqual(MemoryLayout<Quad>.stride, 32, "the shader's layout")
    }

    func testTemposAreWrittenWithoutNeedlessDecimals() {
        for (milli, text) in [(92_000, "92"), (92_500, "92.5"), (120_050, "120.05"), (97_003, "97.003")] {
            let song = Song(
                title: "", key: .init(tonic: "G", mode: "major"), tempoMilliBpm: milli,
                timeSignature: .init(beats: 6, unit: 8), parts: [], sections: [], clips: [], takes: [],
                lines: [])
            XCTAssertEqual(song.tempo, text)
            XCTAssertEqual(song.summary, "G major · \(text) BPM · 6/8")
        }
    }

    func testInputLevelsHoldWarningsAndFallSlowly() {
        var level = InputLevel()
        level.update(peak: 0, seconds: 0.03)
        XCTAssertEqual(level.lit, 0)
        XCTAssertEqual(level.verdict, .none)
        level.update(peak: 0.1, seconds: 0.03) // -20 dBFS
        XCTAssertEqual(level.verdict, .good)
        XCTAssertEqual(level.lit, 10)
        level.update(peak: 1, seconds: 0.03)
        XCTAssertEqual(level.verdict, .tooLoud)
        XCTAssertEqual(level.lit, 16)
        level.update(peak: 0.1, seconds: 1)
        XCTAssertEqual(level.verdict, .tooLoud, "gone before it can be read")
        XCTAssertEqual(level.lit, 10)
        level.update(peak: 0.1, seconds: 1.1)
        XCTAssertEqual(level.verdict, .good)
        level.update(peak: 0, seconds: 1)
        XCTAssertEqual(level.verdict, .good, "a breath is not a missing signal")
        level.update(peak: 0, seconds: 1.1)
        XCTAssertEqual(level.verdict, .none)
        XCTAssertEqual(level.lit, 0)
    }
}
