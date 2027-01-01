import AppKit
import Metal
import SwiftUI
import XCTest

@testable import TonewoodShell
@testable import TonewoodUI

/// Lays out every view against the simulated interface. With TONEWOOD_PICTURES
/// set to a folder, also saves how each looks. The Metal timeline is not in
/// those pictures; it has its own.
@MainActor
final class ShellPictures: XCTestCase {
    private var folder: URL? {
        ProcessInfo.processInfo.environment["TONEWOOD_PICTURES"].map { URL(fileURLWithPath: $0) }
    }

    func testEveryViewLaysOut() async throws {
        _ = NSApplication.shared
        let suite = "tonewood-pictures-\(UUID().uuidString)"
        let labels = FileManager.default.temporaryDirectory.appendingPathComponent("\(suite)/io-aliases.txt")
        defer {
            UserDefaults.standard.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: labels.deletingLastPathComponent())
        }
        let model = AppModel(
            engine: try XCTUnwrap(Engine(simulated: true, loopback: true)),
            settings: try XCTUnwrap(UserDefaults(suiteName: suite)), labelFile: labels)

        func wait(until condition: () -> Bool) async throws {
            for _ in 0..<1_000 {
                model.tick()
                if condition() { return }
                try await Task.sleep(nanoseconds: 5_000_000)
            }
            XCTFail("the simulated interface is not ready: \(model.message ?? "")")
        }

        try await wait { model.devices.contains(where: \.isSimulated) && model.notice != nil }
        try save(RootView(model: model), "0-not-connected")
        try FileManager.default.createDirectory(
            at: labels.deletingLastPathComponent(), withIntermediateDirectories: true)
        model.newSong(at: labels.deletingLastPathComponent().appendingPathComponent("Coyote Creek.songproj"))
        try await wait { model.song != nil && !model.waitingForDisk }
        model.edit(.key(tonic: "G", mode: "major"))
        model.edit(.tempo(milliBpm: 184_000))
        model.edit(.timeSignature(Song.TimeSignature(beats: 3, unit: 4)))
        try await wait { model.saveState == .saved }
        model.use(try XCTUnwrap(model.devices.first(where: \.isSimulated)))
        try await wait { model.isReady }
        model.setUse(.output(.headphones), channel: 0)
        model.setUse(.input(.mic), channel: 0)
        try await wait { model.hasHeadphones && model.inputKind(0) == .mic && model.isReady }
        for lens in Lens.allCases {
            model.go(to: lens)
            if lens == .track {
                model.playOrStop()
                try await wait { model.level.verdict == .good && model.position.beat == 3 }
            }
            try save(RootView(model: model), "\(lens.rawValue)-\(lens)")
        }
        try save(RecordView(model: model), "11-record-choices", size: nil)
        model.toggleTypedKeys()
        for code: UInt16 in [0, 2, 5, 32] { XCTAssertTrue(model.pressTypedKey(code, typing: false)) }
        for lens in Lens.allCases {
            model.go(to: lens)
            try save(RootView(model: model), "28-typed-keys-\(lens)-smallest", size: CGSize(width: 1100, height: 640))
        }
        model.toggleTypedKeys()
        model.selectedPart = model.parts[0].id
        model.go(to: .stage)
        model.recordOrStop()
        try await wait { model.recording == .countIn(3) }
        try save(RootView(model: model), "12-count-in")
        try await wait { model.recording == .on }
        try save(RootView(model: model), "13-recording")
        try save(RootView(model: model), "14-recording-smallest", size: CGSize(width: 1100, height: 640))
        model.recordOrStop()
        try await wait { model.recording == .off }
        try save(RootView(model: model), "15-recorded")
        model.go(to: .sculpt)
        try await wait { model.outlinesRead >= 1 }
        XCTAssertEqual(model.recordings.count, 1)
        try save(RootView(model: model), "15-recorded-in-sculpt")
        model.go(to: .track)
        model.togglePalette()
        try save(RootView(model: model), "5-commands")
        model.palette = nil
        try save(HeadphonesView(model: model) {}, "6-headphones", size: nil)
        // They open from the top bar, whose own text has one line only.
        XCTAssertEqual(height(HeadphonesView(model: model) {}.lineLimit(1)), height(HeadphonesView(model: model) {}))
        XCTAssertEqual(height(RecordView(model: model).lineLimit(1)), height(RecordView(model: model)))
        try save(HeadphonesView(model: model) {}.lineLimit(1), "42-headphones-from-the-bar", size: nil)
        try save(RecordView(model: model).lineLimit(1), "43-record-from-the-bar", size: nil)
        try save(SetupView(model: model), "7-setup", size: nil)
        try save(WhatOutputsFeed(model: model).padding(16).frame(width: 320), "29-headphones-or-speakers", size: nil)
        model.setupPage = .keyboard
        try save(SetupView(model: model), "22-keyboard-controls", size: nil)
        try save(SongSettings(model: model), "9-song-settings", size: nil)
        model.go(to: .write)
        try save(RootView(model: model), "10-smallest-window", size: CGSize(width: 1100, height: 640))

        // Sections with words, on the sheet and across the room.
        for kind in [SectionKind.intro, .verse, .chorus, .bridge, .outro] { model.add(kind) }
        model.setCapo(2)
        for (section, words) in [
            (0, "[G] [Em7] [Cadd9] [D]"),
            (
                1,
                "[G]We left the [Em7]porchlight [Cadd9]burning past the [D]pine-line ridge,\n"
                    + "[G]Hold the [Em7]lantern steady [Cadd9]while the creek [Dsus4]runs cold."
            ),
            (2, "[Cadd9]Every mile [G/B]of cedar [Am7]remembers [D]how we sang"),
        ] {
            XCTAssertTrue(model.setWords(words, of: model.sections[section]), model.message ?? "")
        }
        model.addArrangement()
        try save(RootView(model: model), "23-song-sheet")
        model.editingWords = model.sections[1].id
        try save(RootView(model: model), "24-typing-words")
        model.editingWords = nil
        model.go(to: model.sections[1])
        try await wait { model.position.bar == model.sections[1].firstBar }
        model.go(to: .track)
        try save(RootView(model: model), "25-teleprompter")
        try save(RootView(model: model), "26-teleprompter-smallest", size: CGSize(width: 1100, height: 640))

        let recorded = labels.deletingLastPathComponent().appendingPathComponent("Recorded.songproj")
        // Closed again at the end of the block.
        do {
            guard case .success(let file) = SongFile.create(at: recorded, title: "Recorded") else {
                return XCTFail("no song to put recordings in")
            }
            XCTAssertNil(file.save())
        }
        try addDemoRecordings(to: recorded)
        let read = model.outlinesRead
        model.openSong(at: recorded)
        try await wait { model.recordings.count == 6 && model.recordings.contains { $0.problem != nil } }
        try await wait { model.outlinesRead >= read + 9 }
        model.go(to: .sculpt)
        for (name, size) in [
            ("11-recordings", CGSize(width: 1710, height: 1040)),
            ("12-recordings-small", CGSize(width: 1280, height: 720)),
        ] {
            try save(RootView(model: model), name, size: size)
        }
        // The names stay in view, and there is a way back.
        model.scroll(byPoints: 650, width: 1200)
        XCTAssertFalse(model.following)
        try save(RootView(model: model), "14-scrolled", size: CGSize(width: 1710, height: 1040))
        model.showPlayhead()
        // As in the prototype: keys and drums muted, bass solo and turned down.
        for index in [3, 5] { model.setMuted(true, model.parts[index]) }
        model.setSolo(true, model.parts[4])
        model.moveLevel(of: model.parts[4], to: -4)
        for (name, size) in [
            ("15-mute-and-solo", CGSize(width: 1710, height: 1040)),
            ("16-mute-and-solo-small", CGSize(width: 1280, height: 720)),
            ("17-mute-and-solo-smallest", CGSize(width: 1100, height: 640)),
        ] {
            try save(RootView(model: model), name, size: size)
        }
        // The same on the stage, where all stand on one spot at first.
        model.go(to: .stage)
        try save(RootView(model: model), "28-stage-at-first", size: CGSize(width: 1710, height: 1040))
        for (index, place) in [(0.0, 18.0), (-28, 36), (34, 44), (22, 56), (0, 32), (0, 68)].enumerated() {
            model.place(model.parts[index], pan: place.0, distance: place.1)
        }
        model.setFade(bars: 8)
        for (name, size) in [
            ("29-stage", CGSize(width: 1710, height: 1040)), ("30-stage-small", CGSize(width: 1280, height: 720)),
            ("31-stage-smallest", CGSize(width: 1100, height: 640)),
        ] {
            try save(RootView(model: model), name, size: size)
        }
        for _ in 0..<7 { model.undo() }
        XCTAssertNil(model.fade)
        XCTAssertFalse(model.hearsRoom)
        model.go(to: .sculpt)
        for _ in 0..<4 { model.undo() }
        model.selectedPart = model.parts[1].id
        model.holdLevel(true)
        for (goal, value) in [
            (ToneGoal.body, -3.5), (.detail, 4), (.glue, 60), (.tape, 35), (.room(.vocal), 30),
        ] {
            model.moveTone(goal, to: value)
        }
        model.holdLevel(false)
        XCTAssertEqual(model.tone.map(\.value), [-3.5, 4, 60, 35, 30, 0])
        for (name, size) in [
            ("18-tone", CGSize(width: 1710, height: 1040)), ("19-tone-small", CGSize(width: 1280, height: 720)),
            ("20-tone-smallest", CGSize(width: 1100, height: 640)),
        ] {
            try save(RootView(model: model), name, size: size)
        }
        model.toneFolded = true
        try save(RootView(model: model), "21-tone-folded", size: CGSize(width: 1280, height: 720))
        model.toneFolded = false
        for _ in 0..<5 { model.undo() }
        XCTAssertTrue(model.tone.allSatisfy { $0.value == 0 })
        XCTAssertFalse(model.parts.contains { $0.soloOrMute != nil || $0.level != 0 })
        // Each instrument, and none, once the last message has gone.
        try await wait { model.message == nil }
        model.selectedPart = model.parts[3].id
        XCTAssertEqual(model.editor, .instrument)
        try save(RootView(model: model), "32-no-instrument", size: CGSize(width: 1280, height: 720))
        for kind in InstrumentKind.allCases {
            XCTAssertTrue(model.choose(instrument: kind))
            if kind == .organ {
                XCTAssertTrue(model.set(percussion: .third) && model.set(.slow, true) && model.set(vibrato: .c3))
            }
            for (name, size) in [
                ("33-\(kind)", CGSize(width: 1710, height: 1040)), ("34-\(kind)-small", CGSize(width: 1280, height: 720)),
                ("35-\(kind)-smallest", CGSize(width: 1100, height: 640)),
            ] {
                try save(RootView(model: model), name, size: size)
            }
        }
        // With the Mac's keyboard as well, there is the least room.
        model.toggleTypedKeys()
        try save(RootView(model: model), "36-typed-keys-synth-smallest", size: CGSize(width: 1100, height: 640))
        model.toggleTypedKeys()
        // The organ had three more changes.
        for _ in 0..<InstrumentKind.allCases.count + 3 { model.undo() }
        XCTAssertNil(model.instrument)
        // The lanes of a part with takes, and bars to record.
        model.selectedPart = try XCTUnwrap(model.recordings.first { $0.problem == nil }).part
        XCTAssertFalse(model.takes.isEmpty)
        model.choose(bars: 3, to: 4)
        try save(RootView(model: model), "18-takes", size: CGSize(width: 1710, height: 1040))
        // What Record takes on a part with an instrument.
        model.selectedPart = try XCTUnwrap(model.parts.first(where: \.isForKeys)).id
        try save(RecordView(model: model), "44-record-notes", size: nil)
        model.lens = .track
        try save(RootView(model: model), "45-track-notes", size: CGSize(width: 1280, height: 720))
        model.lens = .sculpt
        // Lanes, with a recording in one and the rest in none.
        model.forgetBars()
        model.selectedPart = model.parts[1].id
        model.addLane("Neck mic", to: model.parts[1])
        model.addLane("Body mic", to: model.parts[1])
        let guitar = try XCTUnwrap(model.recordings.first { $0.row == .part(model.parts[1].id) })
        let mics = model.laneMoves(of: guitar)
        XCTAssertEqual(mics.count, 2)
        for (size, name) in [
            (CGSize(width: 1710, height: 1040), "37-lanes-first-mic"), (CGSize(width: 1280, height: 720), "38-lanes-small"),
        ] {
            let count = model.lanes(of: model.parts[1]).filter { !$0.isEmpty }.count
            model.move(mics[count], to: model.lanes(of: model.parts[1])[count])
            XCTAssertEqual(model.lanes(of: model.parts[1]).filter { !$0.isEmpty }.count, count + 1)
            XCTAssertEqual(model.takes.count, 2)
            try save(RootView(model: model), name, size: size)
        }
        for voice in [Voice.lead, .double, .double, .high] { model.addLane(voice.title, voice: voice, to: model.parts[0]) }
        model.renamingLane = model.lanes(of: model.parts[0])[3].id
        for (name, size) in [
            ("39-lanes-of-two-parts", CGSize(width: 1710, height: 1040)),
            ("40-lanes-smallest", CGSize(width: 1100, height: 640)),
        ] {
            try save(RootView(model: model), name, size: size)
        }
        model.renamingLane = nil
        if let renderer = TimelineRenderer() {
            let tall = Int(model.height(available: 480))
            let pixels = try draw(
                model.background(of: Timeline(width: 1200, height: Double(tall))), with: renderer, width: 1200, height: tall)
            try write(pixels.picture(), "41-lanes-timeline", to: folder)
        }
        for _ in 0..<8 { model.undo() }
        for part in [model.parts[0], model.parts[1]] { model.toggleLanes(of: part) }
        XCTAssertTrue(model.parts.allSatisfy { model.lanes(of: $0).isEmpty && !model.showsLanes(of: $0) })
        model.selectedPart = try XCTUnwrap(model.recordings.first { $0.problem == nil }).part
        model.choose(bars: 3, to: 4)
        // Its volume being changed by hand.
        let timeline = Timeline(width: 1200, height: 600)
        if let block = model.recordings.first {
            let grip = Grip(handle: .level, block: block)
            model.drag(grip, from: (100, 50), to: (100, 74), on: timeline)
            XCTAssertNotNil(model.held)
            try save(RootView(model: model), "27-volume-of-a-recording", size: CGSize(width: 1710, height: 1040))
            model.letGo()
            model.undo()
        }
        try save(RecordView(model: model), "19-record-some-bars", size: nil)
        model.setRepeats(true)
        try save(RecordView(model: model), "20-record-over-and-over", size: nil)
        model.setRepeats(false)
        model.takesFolded = true
        try save(RootView(model: model), "21-takes-folded", size: CGSize(width: 1280, height: 720))
        model.takesFolded = false
        model.forgetBars()
        guard let renderer = TimelineRenderer() else { return }
        let pixels = try draw(
            model.background(of: Timeline(width: 1200, height: 480)), with: renderer, width: 1200, height: 480)
        // Bar 5 is where the missing recording starts, in the third lane.
        XCTAssertEqual(pixels.blueGreenRed(at: 500, 163), [0x27, 0xBD, 0xF7], "a missing recording is amber")
        // It starts at bar 5: its edge goes round the corner, not into it.
        XCTAssertEqual(pixels.blueGreenRed(at: 400, 163), pixels.blueGreenRed(at: 400, 161), "a round corner")
        XCTAssertEqual(pixels.blueGreenRed(at: 400, 200), [0x27, 0xBD, 0xF7], "the edge below it")
        try write(pixels.picture(), "13-recordings-timeline", to: folder)
    }

    func testTheTimelineIsDrawn() throws {
        guard let renderer = TimelineRenderer() else { throw XCTSkip("no Metal here") }
        let timeline = Timeline(width: 1200, height: 480)
        let quads =
            timeline.background(
                beatsInBars: [Int](repeating: 4, count: 13), parts: BandPart.ofNewSong,
                selected: BandPart.ofNewSong[5].id)
            + [
                try XCTUnwrap(
                    timeline.playhead(at: SongPlace(position: SongPosition(bar: 7, beat: 1), barPart: 0)))
            ]
        let pixels = try draw(quads, with: renderer, width: 1200, height: 480)
        XCTAssertEqual(pixels.blueGreenRed(at: 600, 40), [0xE6, 0xF4, 0xFF], "the playhead, half way")
        XCTAssertEqual(pixels.blueGreenRed(at: 610, 40), [0x12, 0x15, 0x18], "an empty lane")
        XCTAssertGreaterThan(pixels.blueGreenRed(at: 610, 440)[0], 0x12, "the selected lane, at the bottom")
        try write(pixels.picture(), "8-timeline", to: folder)
    }

    private struct Pixels {
        var bytes: [UInt8]
        var width: Int
        var height: Int

        func blueGreenRed(at x: Int, _ y: Int) -> [UInt8] {
            Array(bytes[(y * width + x) * 4..<(y * width + x) * 4 + 3])
        }

        func picture() throws -> NSBitmapImageRep {
            var bytes = bytes
            let image = bytes.withUnsafeMutableBytes { bytes in
                CGContext(
                    data: bytes.baseAddress, width: width, height: height, bitsPerComponent: 8,
                    bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                    bitmapInfo: CGBitmapInfo.byteOrder32Little.rawValue
                        | CGImageAlphaInfo.premultipliedFirst.rawValue)?.makeImage()
            }
            return NSBitmapImageRep(cgImage: try XCTUnwrap(image))
        }
    }

    private func draw(
        _ quads: [Quad], with renderer: TimelineRenderer, width: Int, height: Int
    ) throws -> Pixels {
        let description = MTLTextureDescriptor.texture2DDescriptor(
            pixelFormat: TimelineRenderer.pixelFormat, width: width, height: height, mipmapped: false)
        description.usage = [.renderTarget, .shaderRead]
        description.storageMode = .shared
        let texture = try XCTUnwrap(renderer.device.makeTexture(descriptor: description))
        let commands = try XCTUnwrap(
            renderer.draw(quads, size: SIMD2(Float(width), Float(height)), into: texture))
        commands.commit()
        commands.waitUntilCompleted()
        XCTAssertNil(commands.error)
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        texture.getBytes(
            &bytes, bytesPerRow: width * 4, from: MTLRegionMake2D(0, 0, width, height), mipmapLevel: 0)
        return Pixels(bytes: bytes, width: width, height: height)
    }

    private func height(_ view: some View) -> CGFloat { NSHostingView(rootView: view).fittingSize.height }

    /// Without a `size`, the view takes what it needs.
    private func save(
        _ view: some View, _ name: String, size: CGSize? = CGSize(width: 1470, height: 890)
    ) throws {
        let host = NSHostingView(rootView: view.preferredColorScheme(.dark).background(Theme.deep))
        let size = size ?? host.fittingSize
        host.frame = CGRect(origin: .zero, size: size)
        let window = NSWindow(
            contentRect: host.frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: .darkAqua)
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.2))
        let image = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: image)
        XCTAssertEqual(host.bounds.size, size, "\(name) does not fit")
        try write(image, name, to: folder)
        window.close()
    }

    private func write(_ image: NSBitmapImageRep, _ name: String, to folder: URL?) throws {
        guard let folder else { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
        try png.write(to: folder.appendingPathComponent("\(name).png"))
    }
}
