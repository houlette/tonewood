import XCTest

@testable import TonewoodShell

final class LogicTests: XCTestCase {
    func testCommandsAreFoundByTheirWords() {
        func titles(_ query: String) -> [String] { Command.matching(query).map(\.title) }
        XCTAssertEqual(titles("").count, Command.all.filter(\.isCommon).count)
        XCTAssertEqual(titles("  please "), titles(""))
        XCTAssertEqual(titles("edit the drums"), ["Edit Drums"])
        XCTAssertEqual(titles("drum"), ["Edit Drums"])
        XCTAssertEqual(titles("organs"), ["Edit Keys / Organ"])
        XCTAssertEqual(titles("MOTU"), ["Set up inputs and outputs"])
        XCTAssertEqual(titles("lyrics"), ["Go to Write"])
        XCTAssertEqual(titles("kazoo"), [])
        XCTAssertEqual(Set(Command.all.map(\.id)).count, Command.all.count)
    }

    func testThePaletteWrapsAndStartsOverWhenTyping() {
        var palette = Palette()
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
            let at = SongPosition(beats: meter.beats(atFrame: click, sampleRate: 44_100))
            let before = SongPosition(beats: meter.beats(atFrame: click - 1, sampleRate: 44_100))
            XCTAssertEqual(at.bar, beat / 4 + 1)
            XCTAssertEqual(at.beat, beat % 4 + 1)
            XCTAssertNotEqual(at, before)
        }
        XCTAssertEqual(SongPosition(beats: 0).description, "1 · 1")
    }

    func testThePlayheadFollowsTheClockButNotForLong() {
        var transport = Transport(playing: true, frame: 48_000, hostTime: 1_000_000_000)
        XCTAssertEqual(transport.frame(at: 1_010_000_000), 48_480, accuracy: 0.01)
        XCTAssertEqual(transport.frame(at: 990_000_000), 47_520, accuracy: 0.01)
        XCTAssertEqual(transport.frame(at: 60_000_000_000), 72_000, accuracy: 0.01)
        XCTAssertEqual(Transport(playing: true).frame(at: 0), 0)
        transport.playing = false
        XCTAssertEqual(transport.frame(at: 1_010_000_000), 48_000)
    }

    func testTheTimelineTurnsItsPageAndKeepsInside() {
        let timeline = Timeline(width: 1200, height: 600)
        XCTAssertEqual(Timeline.firstBar(atBeats: 47.9), 0)
        XCTAssertEqual(Timeline.firstBar(atBeats: 48), 12)
        XCTAssertEqual(timeline.x(ofBeats: 24, firstBar: 0), 600)
        XCTAssertEqual(timeline.x(ofBeats: 48, firstBar: 12), 0)
        for beats in [0, 13.7, 47.99, 48, 1000.5] {
            let quads = timeline.quads(beats: beats, selected: .bass)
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
