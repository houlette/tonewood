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
        model.recordOrStop()
        try await wait { model.recording == .countIn(3) }
        try save(RootView(model: model), "12-count-in")
        try await wait { model.recording == .on }
        try save(RootView(model: model), "13-recording")
        try save(RootView(model: model), "14-recording-smallest", size: CGSize(width: 1100, height: 640))
        model.recordOrStop()
        try await wait { model.recording == .off }
        try save(RootView(model: model), "15-recorded")
        model.togglePalette()
        try save(RootView(model: model), "5-commands")
        model.palette = nil
        try save(HeadphonesView(model: model) {}, "6-headphones", size: nil)
        try save(SetupView(model: model), "7-setup", size: nil)
        try save(SongSettings(model: model), "9-song-settings", size: nil)
        model.go(to: .write)
        try save(RootView(model: model), "10-smallest-window", size: CGSize(width: 1100, height: 640))
    }

    func testTheTimelineIsDrawn() throws {
        guard let renderer = TimelineRenderer() else { throw XCTSkip("no Metal here") }
        let (width, height) = (1200, 480)
        let description = MTLTextureDescriptor.texture2DDescriptor(
            pixelFormat: TimelineRenderer.pixelFormat, width: width, height: height, mipmapped: false)
        description.usage = [.renderTarget, .shaderRead]
        description.storageMode = .shared
        let texture = try XCTUnwrap(renderer.device.makeTexture(descriptor: description))
        let quads = Timeline(width: Double(width), height: Double(height)).quads(
            place: SongPlace(position: SongPosition(bar: 7, beat: 1), barPart: 0),
            beatsInBars: [Int](repeating: 4, count: 12), parts: BandPart.ofNewSong,
            selected: BandPart.ofNewSong[5].id)
        let commands = try XCTUnwrap(
            renderer.draw(quads, size: SIMD2(Float(width), Float(height)), into: texture))
        commands.commit()
        commands.waitUntilCompleted()
        XCTAssertNil(commands.error)

        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        texture.getBytes(
            &pixels, bytesPerRow: width * 4, from: MTLRegionMake2D(0, 0, width, height), mipmapLevel: 0)
        let blueGreenRed = { (x: Int, y: Int) in Array(pixels[(y * width + x) * 4..<(y * width + x) * 4 + 3]) }
        XCTAssertEqual(blueGreenRed(600, 40), [0xE6, 0xF4, 0xFF], "the playhead, half way")
        XCTAssertEqual(blueGreenRed(610, 40), [0x12, 0x15, 0x18], "an empty lane")
        XCTAssertGreaterThan(blueGreenRed(610, 440)[0], 0x12, "the selected lane, at the bottom")

        guard let folder else { return }
        let image = pixels.withUnsafeMutableBytes { bytes in
            CGContext(
                data: bytes.baseAddress, width: width, height: height, bitsPerComponent: 8,
                bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGBitmapInfo.byteOrder32Little.rawValue
                    | CGImageAlphaInfo.premultipliedFirst.rawValue)?.makeImage()
        }
        try write(NSBitmapImageRep(cgImage: XCTUnwrap(image)), "8-timeline", to: folder)
    }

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
        if let folder { try write(image, name, to: folder) }
        window.close()
    }

    private func write(_ image: NSBitmapImageRep, _ name: String, to folder: URL) throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
        try png.write(to: folder.appendingPathComponent("\(name).png"))
    }
}
