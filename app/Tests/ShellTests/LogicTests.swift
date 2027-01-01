import Tonewood
import XCTest

@testable import TonewoodShell

final class LogicTests: XCTestCase {
    func testCommandsAreFoundByTheirWords() {
        let all = Command.all(parts: BandPart.ofNewSong)
        func titles(_ query: String) -> [String] { Command.matching(query, in: all).map(\.title) }
        XCTAssertEqual(titles("").count, all.filter(\.isCommon).count)
        XCTAssertEqual(titles("  please "), titles(""))
        XCTAssertEqual(titles("edit the drums"), ["Edit Drums"])
        XCTAssertEqual(
            titles("drum"),
            [
                "Edit Drums", "Mute Drums", "Unmute Drums", "Solo Drums", "Stop soloing Drums", "Turn up Drums",
                "Turn down Drums", "Move Drums to the left", "Move Drums to the right", "Move Drums closer",
                "Move Drums further back", "Show or hide the lanes of Drums",
            ])
        XCTAssertEqual(titles("vocal plate"), ["Use the warm vocal plate"])
        XCTAssertEqual(titles("pan the bass left"), ["Move Bass to the left"])
        XCTAssertEqual(titles("song fade-out"), ["Add or remove the song fade-out"])
        XCTAssertEqual(titles("mute the drums"), ["Mute Drums"])
        XCTAssertEqual(titles("bass louder"), ["Turn up Bass"])
        XCTAssertEqual(titles("edit organs"), ["Edit Keys / Organ"])
        XCTAssertEqual(titles("MOTU"), ["Set up inputs and outputs"])
        XCTAssertEqual(titles("lyrics"), ["Go to Write"])
        XCTAssertEqual(titles("bpm"), ["Change title, key or tempo"])
        XCTAssertEqual(titles("retake"), ["Try again (retake)"])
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

    func testTheTimelineTurnsItsPageAndKeepsInside() throws {
        func place(_ bar: Int, _ part: Double) -> SongPlace {
            SongPlace(position: SongPosition(bar: bar, beat: 1), barPart: part)
        }
        XCTAssertEqual(Timeline(width: 1200, height: 600).x(ofBar: 5.5), 550)
        XCTAssertEqual(Timeline(width: 1200, height: 600, start: 12.5).x(ofBar: 13), 50)
        // The last does not show yet.
        let bars = [4, 4, 1, 6, 3, 4, 4, 4, 4, 4, 4, 32, 4]
        for (bar, part) in [(1, 0), (4, 0.42), (12, 0.999), (13, 0), (251, 0.1)] {
            let timeline = Timeline(width: 1200, height: 600, start: Double((bar - 1) / 12 * 12))
            let quads =
                timeline.background(beatsInBars: bars, parts: BandPart.ofNewSong, selected: 5)
                + [try XCTUnwrap(timeline.playhead(at: place(bar, part)))]
            XCTAssertEqual(quads.count, 6 + 1 + bars.dropLast().reduce(0, +) + 1)
            for quad in quads {
                XCTAssertGreaterThanOrEqual(quad.frame.x, 0)
                XCTAssertGreaterThanOrEqual(quad.frame.y, 0)
                XCTAssertLessThanOrEqual(quad.frame.x + quad.frame.z, 1202)
                XCTAssertLessThanOrEqual(quad.frame.y + quad.frame.w, 600)
            }
            XCTAssertEqual(quads.last?.frame.w, 600, "the playhead is on top")
        }
        XCTAssertNil(Timeline(width: 1200, height: 600, start: 2).playhead(at: place(2, 0.9)))
        XCTAssertNil(Timeline(width: 1200, height: 600, start: 2).playhead(at: place(15, 0)))
        XCTAssertEqual(MemoryLayout<Quad>.stride, 48, "the shader's layout")
        XCTAssertEqual(MemoryLayout<Quad>.offset(of: \.shape), 32)
    }

    func testNamesOnTheStageCoverNothing() {
        // A new song's parts all stand on one spot.
        var spread = BandPart.ofNewSong
        for (index, place) in [(0, 18), (-28, 36), (34, 44), (22, 56), (0, 32), (0, 68)].enumerated() {
            (spread[index].pan, spread[index].distance) = (Double(place.0), Double(place.1))
        }
        var corner = BandPart.ofNewSong
        for index in corner.indices { (corner[index].pan, corner[index].distance, corner[index].level) = (100, 100, 6) }
        let widths = [70.0, 130, 130, 105, 60, 65]
        for (width, height) in [(760.0, 640.0), (560, 380)] {
            let floor = StageFloor(width: width, height: height)
            for parts in [BandPart.ofNewSong, spread, corner] {
                let labels = floor.labels(of: parts, widths: widths, height: 20).map(\.box)
                let markers = parts.map(floor.marker)
                for (index, label) in labels.enumerated() {
                    XCTAssertTrue(label.x >= 0 && label.x + label.width <= width, "\(label)")
                    XCTAssertTrue(label.y >= 0 && label.y + label.height <= height, "\(label)")
                    for other in labels.dropFirst(index + 1) + markers {
                        XCTAssertFalse(label.touches(other, gap: 0), "\(label) is over \(other)")
                    }
                }
            }
        }
        // A drag moves a marker as far as the pointer went.
        let floor = StageFloor(width: 760, height: 640)
        let change = floor.change(x: 100, y: -50)
        XCTAssertEqual(floor.x(ofPan: change.pan) - floor.x(ofPan: 0), 100, accuracy: 1e-9)
        XCTAssertEqual(floor.y(ofDistance: change.distance) - floor.y(ofDistance: 0), -50, accuracy: 1e-9)
    }

    func testPartsSayWhyTheyAreSilentAndHowLoudTheyAre() {
        func parts(_ mix: [(mute: Bool, solo: Bool)]) -> [BandPart] {
            BandPart.all(
                in: mix.map { Song.Part(id: 1, name: "", mute: $0.mute ? true : nil, solo: $0.solo ? true : nil) })
        }
        let one = parts([(true, false), (false, false)])
        XCTAssertEqual(one.map(\.soloOrMute), ["Muted", nil])
        XCTAssertEqual(one.map(\.isSilent), [true, false])
        let solo = parts([(true, false), (false, true), (false, false), (true, true)])
        XCTAssertEqual(solo.map(\.soloOrMute), ["Muted", "Solo", "Silent: another part is solo", "Muted"])
        XCTAssertEqual(solo.map(\.isSilent), [true, false, true, true])
        for (level, text) in [(0, "0.0 dB"), (-0.04, "0.0 dB"), (-0.5, "−0.5 dB"), (5.96, "+6.0 dB"), (-120, "−120.0 dB")] {
            var part = BandPart.ofNewSong[0]
            part.level = level
            XCTAssertEqual(part.levelText, text)
        }
    }

    func testToneFollowsWhatTheSongAlreadyHas() throws {
        func part(_ effects: [Song.Effect], named name: String = "Lead Vocal") -> Song.Part {
            Song.Part(id: 1, name: name, effects: effects)
        }
        func values(_ part: Song.Part) -> [Double] { ToneControl.all(of: part, in: [part]).map(\.value) }
        func edit(_ part: Song.Part, _ goal: ToneGoal, _ value: Double) throws -> ToneEdit {
            let control = try XCTUnwrap(ToneControl.all(of: part, in: [part]).first { $0.id == goal })
            return ToneEdit(part: part, parts: [part], control: control, value: value)
        }
        func band(_ hz: Int, _ gain: Int, on: Bool = true, shape: String = "bell") -> Song.EffectBand {
            Song.EffectBand(on: on, shape: shape, placement: "stereo", frequencyCentiHz: hz * 100, gainCentiDb: gain)
        }
        // The nearest bell counts, whoever made it; cuts and bands that are off do not.
        var eq = Song.Effect(
            id: 9, kind: "eq", blend: 1000,
            bands: [band(220, 0, shape: "low_cut"), band(220, 500, on: false), band(300, 900), band(200, 250)])
        XCTAssertEqual(values(part([eq])), [2.5, 0, 0, 0])
        let moved = try XCTUnwrap(try edit(part([eq]), .body, 4).setting?.last?["set_effect"] as? [String: Any])
        XCTAssertEqual(moved["band"] as? Int, 3)
        XCTAssertEqual((moved["settings"] as? [String: Any])?.keys.sorted(), ["gain_centi_db"])
        // Off, it does nothing, and moving its slider switches it on.
        eq.bypass = true
        XCTAssertEqual(values(part([eq])), [0, 0, 0, 0])
        XCTAssertNotNil(try edit(part([eq]), .body, 4).setting?.first?["set_effect_bypass"])
        // A full EQ gives up a band that is off, or says that it can't.
        eq.bands = [Song.EffectBand](repeating: band(50, 100), count: 12)
        XCTAssertNil(try edit(part([eq]), .body, 4).setting)
        eq.bands?[7].on = false
        let taken = try edit(part([eq]), .body, 4).setting?.last?["set_effect"] as? [String: Any]
        XCTAssertEqual(taken?["band"] as? Int, 7)

        // New effects go before the space around a part.
        let reverb = Song.Effect(id: 5, kind: "reverb", blend: 250)
        let added = try edit(part([eq, reverb]), .glue, 10).adding?["add_effect"] as? [String: Any]
        XCTAssertEqual(added?["index"] as? Int, 1)
        XCTAssertNil(try edit(part([eq, reverb]), .body, 1).adding)

        let names = { (name: String) in ToneControl.all(of: part([], named: name), in: []).first?.name }
        XCTAssertEqual(
            ["Bass", "Bass drum", "Electric Bass", "Drums", "Fiddle"].map(names),
            ["Low end", "Thump", "Low end", "Thump", "Body"])
    }

    /// Two bars of 4/4 at 120, then ten at 60.
    private func slowingPage(from frame: Int64 = 0) -> TimelinePage {
        var frames = [frame]
        for point in 0..<12 * TimelinePage.pointsPerBar {
            frames.append(frames[point] + (point < 2 * TimelinePage.pointsPerBar ? 12_000 : 24_000))
        }
        return TimelinePage(firstBar: 0, frames: frames)
    }

    private func recordedSong(_ clips: [Song.Clip]) -> Song {
        Song(
            title: "", key: .init(tonic: "G", mode: "major"), tempoMilliBpm: 120_000,
            timeSignature: .init(beats: 4, unit: 4),
            parts: [Song.Part(id: 1, name: "Vocals"), Song.Part(id: 2, name: "Bass")], sections: [],
            arrangements: [], activeArrangement: 0, clips: clips,
            takes: (10..<13).map {
                Song.Take(id: $0, file: "Audio/\($0).wav", name: "Take \($0)", frames: 480_000, sampleRate: 48_000)
            })
    }

    private func clip(_ id: UInt64, take: UInt64, part: UInt64 = 1, gain: Int = 0) -> Song.Clip {
        Song.Clip(id: id, part: part, take: take, sourceOffsetFrames: 0, gainCentiDb: gain, fadeInFrames: 0, fadeOutFrames: 0)
    }

    func testPlacesOnAPageFollowTheTempo() {
        let page = slowingPage()
        XCTAssertEqual(page.bar(ofFrame: 96_000), 1, accuracy: 1e-9)
        XCTAssertEqual(page.bar(ofFrame: 192_000), 2, accuracy: 1e-9)
        XCTAssertEqual(page.bar(ofFrame: 192_000 + 96_000), 2.5, accuracy: 1e-9)
        XCTAssertEqual(page.bar(ofFrame: -1), 0)
        XCTAssertEqual(page.bar(ofFrame: 1e12), 12)
        XCTAssertEqual(TimelinePage(firstBar: 7, frames: page.frames).bar(ofFrame: 96_000), 8, accuracy: 1e-9)
        for frame in stride(from: 0.0, through: page.end, by: 7_777) {
            XCTAssertEqual(page.frame(atBar: page.bar(ofFrame: frame)), frame, accuracy: 1e-3)
        }
    }

    func testRecordingsThatSoundTogetherAreOneBlock() {
        let song = recordedSong([
            clip(20, take: 10), clip(21, take: 11), clip(22, take: 12), clip(23, take: 12, part: 2),
            clip(24, take: 10, part: 2),
        ])
        let layout = SongFile.Layout(
            sections: [],
            clips: [
                .init(id: 20, start: 0, end: 96_000), .init(id: 21, start: 1_000, end: 97_000),
                // A crossfade, not a harmony.
                .init(id: 22, start: 90_000, end: 192_000),
                // Beyond the page. Clip 24 does not play at all.
                .init(id: 23, start: 90_000_000, end: 90_096_000),
            ])
        let missing = SongFile.Problem(code: TONEWOOD_SONG_AUDIO_MISSING, text: "is missing")
        var waveforms = [UInt64(12): Waveform(take: song.takes[2], problem: missing)]
        let blocks = RecordingBlock.all(
            song: song, layout: layout, page: slowingPage(), waveforms: waveforms)
        XCTAssertEqual(blocks.map(\.title), ["Take 10 and 1 more", "Take 12: file is missing"])
        XCTAssertEqual(blocks.map(\.problem), [nil, "“Take 12” can't be played: its file is missing."])
        XCTAssertEqual(blocks[0].from, 0)
        XCTAssertEqual(blocks[0].to, 97_000.0 / 96_000, accuracy: 1e-9)

        waveforms = [UInt64(11): Waveform(take: song.takes[1], problem: missing)]
        let one = RecordingBlock.all(song: song, layout: layout, page: slowingPage(), waveforms: waveforms)
        XCTAssertEqual(one[0].title, "Take 10 and 1 more: 1 can't be played")
        // From an earlier page, on to the next.
        let later = RecordingBlock.all(
            song: song, layout: .init(sections: [], clips: [.init(id: 20, start: 0, end: 1e9)]),
            page: slowingPage(from: 96_000), waveforms: [:])
        XCTAssertEqual(later.map { [$0.from, $0.to] }, [[0, 12]])
    }

    func testRowsShareTheHeightUntilLanesNeedIt() {
        let parts = BandPart.ofNewSong
        let lane = { (id: UInt64) in
            PartLane(id: id, part: parts[1].id, name: "\(id)", share: 100, pan: 0, isEmpty: true)
        }
        XCTAssertEqual(TimelineRow.height(of: parts, open: [:], available: 130), 130, "parts always fit")
        XCTAssertEqual(TimelineRow.all(parts, open: [:], height: 600).map(\.top), [0, 100, 200, 300, 400, 500])
        let open = [parts[1].id: OpenLanes(lanes: [lane(50), lane(51)], hasLoose: true)]
        // Room for all of them, then for parts at their least, then for less.
        for available in [900.0, 400, 216, 130] {
            let height = TimelineRow.height(of: parts, open: open, available: available)
            let rows = TimelineRow.all(parts, open: open, height: height)
            XCTAssertEqual(
                rows.map(\.id),
                [
                    .part(1), .part(2), .lane(50), .lane(51), .loose(2), .tools(2), .part(3), .part(4), .part(5),
                    .part(6),
                ])
            for (row, next) in zip(rows, rows.dropFirst()) {
                XCTAssertEqual(row.top + row.height, next.top, accuracy: 1e-9)
            }
            XCTAssertEqual(rows.last.map { $0.top + $0.height } ?? 0, height, accuracy: 1e-9)
            XCTAssertGreaterThanOrEqual(rows[0].height, min(36, available / 6) - 1e-9)
        }
        XCTAssertEqual(TimelineRow.height(of: parts, open: open, available: 900), 900)
        XCTAssertEqual(TimelineRow.height(of: parts, open: open, available: 300), 336)
    }

    func testAnOpenPartShowsItsRecordingsAgainInTheirLanes() throws {
        var clips = [clip(20, take: 10), clip(21, take: 11), clip(22, take: 12)]
        (clips[0].lane, clips[1].lane) = (50, 51)
        let song = recordedSong(clips)
        let layout = SongFile.Layout(
            sections: [], clips: (20..<23).map { .init(id: $0, start: 96_000, end: 192_000) })
        let closed = RecordingBlock.all(song: song, layout: layout, page: slowingPage(), waveforms: [:])
        XCTAssertEqual(closed.map(\.title), ["Take 10 and 2 more"])
        let blocks = RecordingBlock.all(song: song, layout: layout, page: slowingPage(), waveforms: [:], open: [1])
        XCTAssertEqual(blocks.map(\.row), [.part(1), .loose(1), .lane(50), .lane(51)])
        XCTAssertEqual(blocks.map(\.title), ["Take 10 and 2 more", "Take 12", "Take 10", "Take 11"])

        // The cursor takes hold of all of them in the part, and of one in its lane.
        let parts = BandPart.all(in: song.parts)
        let lanes = [50, 51].map { PartLane(id: $0, part: 1, name: "", share: 100, pan: 0, isEmpty: false) }
        let open = [UInt64(1): OpenLanes(lanes: lanes, hasLoose: true)]
        let timeline = Timeline(width: 1200, height: 320)
        let grip = { (x: Double, y: Double) in
            timeline.grip(atX: x, y: y, parts: parts, blocks: blocks, page: self.slowingPage(), open: open)
        }
        XCTAssertEqual(grip(150, 90)?.block.clips.count, 3)
        XCTAssertEqual(grip(150, 115)?.block.clips.map(\.id), [20])
        XCTAssertEqual(grip(150, 145)?.block.clips.map(\.id), [21])
        XCTAssertEqual(grip(150, 175)?.block.clips.map(\.id), [22])
        XCTAssertNil(grip(150, 205), "where lanes are added")
        XCTAssertEqual(grip(102, 107)?.handle, .fadeIn)
        XCTAssertEqual(grip(102, 122)?.handle, .start)
        // Each is drawn inside its own row.
        let beats = Array(repeating: 4, count: 12)
        for (index, top) in [(1, 160.0), (2, 100), (3, 130)] {
            let empty = timeline.background(beatsInBars: beats, parts: parts, selected: 9, page: slowingPage(), open: open)
            let drawn = timeline.background(
                beatsInBars: beats, parts: parts, selected: 9, page: slowingPage(), blocks: [blocks[index]], open: open)
            XCTAssertGreaterThan(drawn.count, empty.count)
            for quad in drawn[empty.count...] {
                XCTAssertGreaterThanOrEqual(Double(quad.frame.y), top)
                XCTAssertLessThanOrEqual(Double(quad.frame.y + quad.frame.w), top + 30)
            }
        }
    }

    func testNotesAreDrawnInTheirLaneByHeight() throws {
        let clip = SongFile.Layout.NoteClip(
            id: 30, part: 2, start: 96_000, end: 192_000,
            notes: [[96_000, 144_000, 60], [144_000, 192_000, 72], [500_000_000, 500_000_001, 48]])
        let away = SongFile.Layout.NoteClip(id: 31, part: 2, start: 500_000_000, end: 500_000_001, notes: [])
        let blocks = NoteBlock.all([clip, away], page: slowingPage())
        XCTAssertEqual(blocks.map(\.id), [30])
        XCTAssertEqual(blocks[0].keys, 48...72)
        XCTAssertEqual(blocks[0].notes.map(\.key), [60, 72])
        XCTAssertEqual([blocks[0].from, blocks[0].to], [1, 2])
        let parts = BandPart.all(in: recordedSong([]).parts)
        let timeline = Timeline(width: 1200, height: 200)
        let beats = Array(repeating: 4, count: 12)
        let empty = timeline.background(beatsInBars: beats, parts: parts, selected: 1)
        let all = timeline.background(
            beatsInBars: beats, parts: parts, selected: 1, page: slowingPage(), notes: blocks)
        let drawn = Array(all[empty.count...])
        XCTAssertEqual(drawn.count, 3)
        for quad in drawn {
            XCTAssertGreaterThanOrEqual(quad.frame.x, 100)
            XCTAssertLessThanOrEqual(quad.frame.x + quad.frame.z, 200)
            XCTAssertGreaterThanOrEqual(quad.frame.y, 103, "in the second lane")
            XCTAssertLessThanOrEqual(quad.frame.y + quad.frame.w, 199)
        }
        XCTAssertEqual(drawn[1].frame.x, 100)
        XCTAssertEqual(drawn[2].frame.x, 150)
        XCTAssertLessThan(drawn[2].frame.y, drawn[1].frame.y, "the higher key is higher up")
    }

    func testRecordingsAreDrawnInTheirLaneAtTheirLoudness() throws {
        // 6 dB down.
        let song = recordedSong([clip(20, take: 10, part: 2, gain: -602)])
        let layout = SongFile.Layout(sections: [], clips: [.init(id: 20, start: 96_000, end: 192_000)])
        // Loud for the first second, and nothing read after a second and a half.
        let read = (0..<281).map { SIMD2<Float>($0 < 188 ? -0.5 : -0.1, $0 < 188 ? 1 : 0.1) }
        let waveforms = [UInt64(10): Waveform(take: song.takes[0], peaks: read)]
        XCTAssertFalse(waveforms[10]!.isRead)
        let blocks = RecordingBlock.all(song: song, layout: layout, page: slowingPage(), waveforms: waveforms)
        let parts = BandPart.all(in: song.parts)
        let timeline = Timeline(width: 1200, height: 200)
        let empty = timeline.background(beatsInBars: Array(repeating: 4, count: 12), parts: parts, selected: 1)
        let all = timeline.background(
            beatsInBars: Array(repeating: 4, count: 12), parts: parts, selected: 1, page: slowingPage(),
            blocks: blocks, waveforms: waveforms)
        let block = all[empty.count...]
        for quad in block {
            XCTAssertGreaterThanOrEqual(quad.frame.x, 100)
            XCTAssertLessThanOrEqual(quad.frame.x + quad.frame.z, 200)
            XCTAssertGreaterThanOrEqual(quad.frame.y, 103, "in the second lane")
            XCTAssertLessThanOrEqual(quad.frame.y + quad.frame.w, 199)
        }
        // One bar is two seconds and 100 points wide.
        let columns = block.filter { $0.frame.z == 1 && $0.color.w < 1 }
        XCTAssertEqual(columns.map(\.frame.x), (100..<175).map(Float.init))
        let (loud, quiet) = (try XCTUnwrap(columns.first), try XCTUnwrap(columns.last))
        let half = Float((93.0 - 17) / 2 - 1)
        XCTAssertEqual(loud.frame.w, half * 0.75, accuracy: 0.05)
        XCTAssertEqual(quiet.frame.w, half * 0.1, accuracy: 0.05)
    }

    func testBlocksAreRoundOnlyWhereTheyEnd() throws {
        // Louder than it can be drawn, all the way.
        let song = recordedSong([clip(20, take: 10)])
        let layout = SongFile.Layout(sections: [], clips: [.init(id: 20, start: 96_000, end: 192_000)])
        let read = [SIMD2<Float>](repeating: SIMD2(-1, 1), count: 375)
        let waveforms = [UInt64(10): Waveform(take: song.takes[0], peaks: read)]
        let page = slowingPage()
        let blocks = RecordingBlock.all(song: song, layout: layout, page: page, waveforms: waveforms)
        func block(start: Double) -> [Quad] {
            let timeline = Timeline(width: 1200, height: 200, start: start)
            return timeline.background(
                beatsInBars: [], parts: BandPart.all(in: song.parts), selected: 2, page: page, blocks: blocks,
                waveforms: waveforms
            ).filter { $0.shape.x > 0 || $0.color.w == 0.9 }
        }
        // From bar 2 to bar 3, all in view.
        let whole = block(start: 0)
        let edge = try XCTUnwrap(whole.last)
        XCTAssertEqual(edge.frame, SIMD4(100, 3, 100, 93))
        XCTAssertEqual(edge.shape, SIMD2(5, 1))
        let columns = whole.filter { $0.color.w == 0.9 }
        XCTAssertEqual(columns.count, 100)
        let bottoms = columns.map { $0.frame.y + $0.frame.w }
        XCTAssertEqual(bottoms[50], 95, accuracy: 0.01)
        XCTAssertLessThan(bottoms[0], 93.5, "sticks out of the corner")
        XCTAssertEqual(bottoms[0], bottoms[99], accuracy: 0.01)

        // Half of it scrolled away to the left: that end's corners are too.
        let cut = block(start: 1.5)
        let cutEdge = try XCTUnwrap(cut.last)
        XCTAssertEqual(cutEdge.frame.x, -6)
        XCTAssertEqual(cutEdge.frame.x + cutEdge.frame.z, 50)
        let left = try XCTUnwrap(cut.first { $0.color.w == 0.9 })
        XCTAssertEqual(left.frame.x, 0)
        XCTAssertEqual(left.frame.y + left.frame.w, 95, accuracy: 0.01)
    }

    func testWaveformsKeepTheirShapeAsTheyScroll() {
        let song = recordedSong([clip(20, take: 10)])
        let layout = SongFile.Layout(sections: [], clips: [.init(id: 20, start: 0, end: 480_000)])
        let read = (0..<1_875).map { SIMD2<Float>(0, Float($0 * 7_919 % 100) / 100) }
        let waveforms = [UInt64(10): Waveform(take: song.takes[0], peaks: read)]
        let page = slowingPage()
        let blocks = RecordingBlock.all(song: song, layout: layout, page: page, waveforms: waveforms)
        // An odd width: a bar is not a whole number of points.
        func columns(start: Double) -> [Float: Float] {
            let timeline = Timeline(width: 1_001, height: 200, start: start)
            let quads = timeline.background(
                beatsInBars: [], parts: BandPart.all(in: song.parts), selected: 2, page: page, blocks: blocks,
                waveforms: waveforms)
            let drawn = quads.filter { $0.frame.z == 1 && $0.color.w == 0.9 }
            XCTAssertTrue(drawn.allSatisfy { $0.frame.x >= 0 && $0.frame.x < 1_001 })
            return Dictionary(uniqueKeysWithValues: drawn.map { ($0.frame.x, $0.frame.w) })
        }
        let still = columns(start: 0)
        for points in [1.0, 40, 83.4, 200] {
            let moved = columns(start: points / 1_001 * 12)
            XCTAssertGreaterThan(moved.count, 50)
            for (x, height) in moved {
                XCTAssertEqual(height, still[x + Float(points.rounded())] ?? -1, accuracy: 1e-3)
            }
        }
    }

    func testTheBarUnderThePointerIsTheOneDrawnThere() {
        for start in [0.0, 3.37] {
            let timeline = Timeline(width: 1_001, height: 40, start: start)
            for bar in [0.0, 4.5, 12.25] {
                XCTAssertEqual(timeline.bar(atX: timeline.x(ofBar: bar)), bar, accuracy: 1e-9)
            }
        }
        XCTAssertEqual(Timeline(width: 0, height: 0).bar(atX: 5), 0)
    }

    func testSectionsAreCommandsWhateverTheyAreCalled() {
        let sections = ["Track", "Chorus", "Bridge", "Chorus"].enumerated().map {
            SongSection(id: UInt64($0), name: $1, firstBar: 8 * $0 + 1, bars: 8)
        }
        let all = Command.all(parts: BandPart.ofNewSong, sections: sections)
        XCTAssertEqual(Set(all.map(\.id)).count, all.count)
        XCTAssertEqual(
            Command.matching("go to chorus", in: all).map(\.title),
            ["Go to Chorus at bar 9", "Go to Chorus at bar 25"])
        XCTAssertEqual(
            Command.matching("bridge", in: all).map(\.action),
            [
                .addSection(.bridge), .section(2), .words(2), .duplicateSection(2), .slow(2),
                .moveSection(2, -1), .moveSection(2, 1), .choose(2),
            ])
        XCTAssertFalse(all.contains { $0.action == .moveSection(0, -1) || $0.action == .moveSection(3, 1) })
    }

    func testTemposAreWrittenWithoutNeedlessDecimals() {
        for (milli, text) in [(92_000, "92"), (92_500, "92.5"), (120_050, "120.05"), (97_003, "97.003")] {
            let song = Song(
                title: "", key: .init(tonic: "G", mode: "major"), tempoMilliBpm: milli,
                timeSignature: .init(beats: 6, unit: 8), parts: [], sections: [], arrangements: [],
                activeArrangement: 0, clips: [], takes: [])
            XCTAssertEqual(song.tempo, text)
            XCTAssertEqual(song.summary, "G major · \(text) BPM · 6/8")
        }
    }

    func testAQuietInputIsNotCalledGood() {
        var level = InputLevel()
        let room: Float = 0.007 // -43 dBFS
        level.update(peak: room, seconds: 0.5)
        XCTAssertEqual(level.verdict, .none, "said too soon")
        level.update(peak: 0.045, seconds: 0.5) // -27 dBFS
        XCTAssertEqual(level.verdict, .tooQuiet)
        XCTAssertGreaterThan(level.lit, 0)
        level.update(peak: 0.1, seconds: 0.03)
        XCTAssertEqual(level.verdict, .good)
        level.update(peak: room, seconds: 5)
        XCTAssertEqual(level.verdict, .good, "a rest between phrases is not too quiet")
        level.update(peak: room, seconds: 1.1)
        XCTAssertEqual(level.verdict, .tooQuiet)
        level.update(peak: 0, seconds: 2)
        XCTAssertEqual(level.verdict, .none)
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

    func testControlsAreRememberedAndHaveOneJobEach() {
        let id = { (number: Int) in ControlID(keyboard: "Key Studio 2", channel: 3, number: number) }
        var map = ControlMap()
        XCTAssertNil(map.target(of: ControlID(keyboard: "Other", channel: 16, number: 117)))
        let play = ControlID(keyboard: "Oxygen 25", channel: 16, number: 117)
        XCTAssertEqual(map.target(of: play), .play)
        XCTAssertNil(map.target(of: ControlID(keyboard: "Oxygen 25", channel: 1, number: 117)))
        XCTAssertEqual(map.source(of: .play), "On an Oxygen 25, its own button")
        map.learn(.body, from: id(20))
        map.learn(.body, from: id(21))
        map.learn(.record, from: play)
        XCTAssertNil(map.target(of: id(20)))
        XCTAssertEqual(map.target(of: id(21)), .body)
        XCTAssertEqual(map.target(of: play), .record)
        XCTAssertEqual(map.source(of: .play), "Not set")
        XCTAssertEqual(ControlMap(saved: map.saved), map)
        XCTAssertEqual(ControlMap(saved: ["nonsense": "body", "1 2 x": "nonsense"]), ControlMap())
        map.forget(.record)
        XCTAssertEqual(map.target(of: play), .play)
    }

    func testAKnobTakesHoldWhereTheValueIs() {
        var knob = Pickup()
        XCTAssertFalse(knob.takes("a", at: 0.5, place: 0.1))
        XCTAssertFalse(knob.takes("a", at: 0.5, place: 0.3))
        XCTAssertTrue(knob.takes("a", at: 0.5, place: 0.6))
        knob.gave("a", 0.6)
        XCTAssertTrue(knob.takes("a", at: 0.6, place: 0.9))
        knob.gave("a", 0.9)
        // Moved by something else, or another part.
        XCTAssertFalse(knob.takes("a", at: 0.2, place: 0.8))
        XCTAssertFalse(knob.takes("b", at: 0.2, place: 0.8))
        XCTAssertTrue(knob.takes("b", at: 0.79, place: 0.8))
    }

    func testNewSectionsAreNumbered() {
        XCTAssertEqual(SectionKind.verse.name(after: []), "Verse 1")
        XCTAssertEqual(SectionKind.verse.name(after: ["Verse 1", "Chorus 1"]), "Verse 2")
        XCTAssertEqual(SectionKind.verse.name(after: ["Verse", "Verse 2"]), "Verse 3")
        XCTAssertEqual(SectionKind.bridge.name(after: []), "Bridge")
        XCTAssertEqual(SectionKind.bridge.name(after: ["Bridge"]), "Bridge 2")
    }

    func testThePromptFollowsThePlayhead() {
        let first = [Cell(at: 0, chord: "G", words: "We left the"), Cell(at: 1, chord: "Em7", words: "porchlight")]
        let second = [Cell(at: 1.75, words: "and"), Cell(at: 2, chord: "C", words: "went")]
        var section = SongSection(id: 1, name: "Verse", firstBar: 1, bars: 4)
        XCTAssertNil(Prompt.at(0, in: [section]))
        section.phrases = [Phrase(cells: first), Phrase(cells: [Cell(at: 1.5)]), Phrase(cells: second)]
        XCTAssertEqual(Prompt.at(0, in: [section]), Prompt(now: first, current: 0, next: second))
        XCTAssertEqual(Prompt.at(1.2, in: [section]), Prompt(now: first, current: 1, next: second))
        XCTAssertEqual(Prompt.at(1.75, in: [section]), Prompt(now: second, current: 0, next: []))
        XCTAssertEqual(Prompt.at(40, in: [section]), Prompt(now: second, current: 1, next: []))
        // Before the first words they are already up.
        section.phrases = [Phrase(cells: second)]
        XCTAssertEqual(Prompt.at(0, in: [section]), Prompt(now: second, current: nil, next: []))
    }

    func testALongLineIsReadInPieces() {
        let words = ["We left the", "porchlight", "burning past the", "pine-line ridge,"]
        let cells = words.enumerated().map { Cell(at: Double($0), chord: "G", words: $1) }
        XCTAssertEqual(Phrase(cells: cells).screens, [Array(cells[..<2]), Array(cells[2...])])
        XCTAssertEqual(Phrase(cells: Array(cells[..<2])).screens.count, 1)
        XCTAssertEqual(Phrase(cells: [Cell(at: 0)]).screens, [])
        let chords = (0..<8).map { Cell(at: Double($0), chord: "Em7") }
        XCTAssertEqual(Phrase(cells: chords).screens, [chords])
    }

    func testTypedKeysAreMIDI() {
        var keys = TypedKeys()
        XCTAssertEqual(TypedKeys.keys.map(\.step), Array(0...17))
        XCTAssertEqual(TypedKeys.keys.filter(\.isBlack).map(\.label), ["W", "E", "T", "Y", "U", "O", "P"])
        XCTAssertEqual(keys.press(0), [0x90, 60, 96])
        XCTAssertEqual(keys.press(0), [], "it is down already")
        XCTAssertNil(keys.press(49), "Space plays the song")
        // K is an octave above A: an octave down, it is the same note.
        XCTAssertEqual(keys.press(6), [])
        XCTAssertEqual(keys.octave, 3)
        XCTAssertEqual(keys.press(40), [0x90, 60, 96])
        XCTAssertEqual(keys.release(0), [], "K still holds it")
        XCTAssertEqual(keys.release(40), [0x80, 60, 0])
        XCTAssertEqual(keys.release(40), [])
        for _ in 0..<20 { _ = keys.press(9) }
        XCTAssertEqual(keys.velocity, 126)
        XCTAssertFalse(keys.canBeHarder)
        for _ in 0..<20 { _ = keys.press(7) }
        XCTAssertFalse(keys.canGoHigher)
        XCTAssertEqual(keys.press(39), [0x90, 113, 126])
        XCTAssertEqual(keys.press(48), [0xB0, 64, 127])
        XCTAssertEqual(keys.releaseAll(), [0x80, 113, 0, 0xB0, 64, 0])
        XCTAssertEqual(keys.releaseAll(), [])
        for _ in 0..<20 {
            _ = keys.press(6)
            _ = keys.press(8)
        }
        XCTAssertEqual([keys.octave, keys.velocity], [1, 16])
    }

    func testAMacsOwnSpeakersCanBePlayedThrough() {
        var raw = TonewoodDevice()
        raw.output_channels = 2
        raw.sample_rates = UInt32(TONEWOOD_RATE_48000)
        XCTAssertTrue(AudioDevice(raw).isUsable)
        (raw.input_channels, raw.output_channels) = (1, 0)
        XCTAssertFalse(AudioDevice(raw).isUsable, "its mic alone")
    }

    /// A Mac shows a headset as two devices.
    func testAHeadsetIsHeadphonesWithAMic() throws {
        func device(_ name: String, in inputs: Int, out outputs: Int, rates: Int32...) -> AudioDevice {
            var device = AudioDevice(TonewoodDevice())
            (device.uid, device.name, device.inputs, device.outputs) = ("uid of \(name)", name, inputs, outputs)
            device.rates = UInt32(rates.reduce(0, |))
            device.buffers = 32...4_096
            return device
        }
        let phones = device("Headphones", in: 0, out: 2, rates: TONEWOOD_RATE_44100, TONEWOOD_RATE_48000)
        let mic = device("Mic", in: 1, out: 0, rates: TONEWOOD_RATE_48000, TONEWOOD_RATE_96000)
        let bluetooth = device("AirPods", in: 1, out: 0)
        let motu = device("MOTU", in: 10, out: 14, rates: TONEWOOD_RATE_48000)
        let all = [phones, mic, bluetooth, motu]

        let headset = try XCTUnwrap(phones.joined(with: mic))
        XCTAssertEqual([headset.inputs, headset.outputs], [1, 2])
        XCTAssertTrue(headset.supports(rate: 48_000))
        XCTAssertFalse(headset.supports(rate: 44_100))
        XCTAssertNil(phones.joined(with: bluetooth), "no rate in common")
        XCTAssertNil(motu.joined(with: mic), "it has inputs of its own")
        XCTAssertNil(phones.joined(with: motu))

        let found = try XCTUnwrap(AudioDevice.find(headset.uid, in: all))
        XCTAssertEqual([found.device, found.output, found.mic], [headset, phones, mic])
        XCTAssertNil(AudioDevice.find(headset.uid, in: [phones]), "the mic is unplugged")
        XCTAssertNil(AudioDevice.find(phones.uid, in: all)?.mic)
        XCTAssertNil(AudioDevice.find(nil, in: all))
    }

    private func device(_ uid: String, in inputs: Int, out outputs: Int) -> AudioDevice {
        var device = AudioDevice(TonewoodDevice())
        (device.uid, device.name, device.inputs, device.outputs) = (uid, uid, inputs, outputs)
        device.rates = UInt32(TONEWOOD_RATE_48000)
        device.buffers = 32...4_096
        return device
    }

    func testAnotherDeviceStandsInOnlyWhileTheChosenOneIsAway() throws {
        let speakers = device("BuiltInSpeakerDevice", in: 0, out: 2)
        let jack = device("BuiltInHeadphoneOutputDevice", in: 0, out: 2)
        let (phones, mic) = (device("phones", in: 0, out: 2), device("mic", in: 1, out: 0))
        let headset = try XCTUnwrap(phones.joined(with: mic))
        func best(_ chosen: String?, _ devices: [AudioDevice]) -> AudioDevice? {
            AudioDevice.best(chosen, in: devices, standIn: AudioDevice.mac)
        }
        XCTAssertEqual(best(headset.uid, [speakers, phones, mic]), headset)
        XCTAssertEqual(best(headset.uid, [speakers, phones]), phones, "only the mic is away")
        XCTAssertEqual(best(headset.uid, [speakers, mic]), speakers)
        XCTAssertEqual(best(headset.uid, [speakers, mic, jack]), jack)
        XCTAssertEqual(best(nil, [speakers, phones]), speakers)
        XCTAssertNil(best("phones", [mic]))
        XCTAssertNil(AudioDevice.best("phones", in: [speakers]) { _ in nil })
    }

    func testOnlyWhatIsCertainIsLabelledWithoutAsking() throws {
        let speakers = device("BuiltInSpeakerDevice", in: 0, out: 2)
        let jack = device("BuiltInHeadphoneOutputDevice", in: 0, out: 2)
        let (phones, mic) = (device("phones", in: 0, out: 2), device("mic", in: 1, out: 0))
        let other = device("other mic", in: 1, out: 0)
        XCTAssertEqual(speakers.knownLabels(besides: []).map(\.use), [.output(.speakers), .output(.speakers)])
        for unknown in [jack, phones, device("MOTU", in: 10, out: 14)] {
            XCTAssertEqual(unknown.knownLabels(besides: []), [], unknown.name)
        }
        // A mic can always be told, and a changed mic leaves headphones what they were.
        let headset = try XCTUnwrap(phones.joined(with: mic))
        XCTAssertEqual(headset.knownLabels(besides: []).map(\.use), [.input(.mic)])
        let labels = [0, 1].map {
            ChannelLabel(deviceUID: headset.uid, channel: $0, name: "Output \($0 + 1)", use: .output(.headphones))
        }
        let changed = try XCTUnwrap(phones.joined(with: other)).knownLabels(besides: labels)
        XCTAssertEqual(changed.map(\.use), [.output(.headphones), .output(.headphones), .input(.mic)])
        XCTAssertEqual(phones.knownLabels(besides: labels).map(\.use), [.output(.headphones), .output(.headphones)])
        XCTAssertEqual(headset.knownLabels(besides: labels).map(\.use), [.input(.mic)], "what was said stays")
        // Told two things, it takes the one that can't feed back.
        let doubt = labels + [ChannelLabel(deviceUID: "phones", channel: 0, name: "", use: .output(.speakers))]
        let third = try XCTUnwrap(phones.joined(with: device("third mic", in: 1, out: 0)))
        XCTAssertEqual(third.knownLabels(besides: doubt).first?.use, .output(.speakers))
    }
}
