import XCTest

@testable import TonewoodShell

/// The app's model driving the real engine on its simulated device, whose
/// inputs carry its outputs.
@MainActor
final class AppModelTests: XCTestCase {
    private var folder = URL(fileURLWithPath: "/")
    private var suite = ""

    override func setUp() async throws {
        suite = "tonewood-tests-\(UUID().uuidString)"
        folder = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
    }

    override func tearDown() async throws {
        UserDefaults(suiteName: suite)?.removePersistentDomain(forName: suite)
        try? FileManager.default.removeItem(at: folder)
    }

    private var labelFile: URL { folder.appendingPathComponent("labels/io-aliases.txt") }

    private func makeModel() throws -> AppModel {
        AppModel(
            engine: try XCTUnwrap(Engine(simulated: true, loopback: true)),
            settings: try XCTUnwrap(UserDefaults(suiteName: suite)), labelFile: labelFile)
    }

    /// Ticks as the app does until `condition` holds.
    private func wait(
        _ model: AppModel, _ what: String, line: UInt = #line, until condition: () -> Bool
    ) async throws {
        for _ in 0..<1_000 {
            model.tick()
            if condition() { return }
            try await Task.sleep(nanoseconds: 5_000_000)
        }
        XCTFail("never: \(what). Message: \(model.message ?? "none")", line: line)
        throw CancellationError()
    }

    private func openSimulated(_ model: AppModel) async throws {
        try await wait(model, "listed") { model.devices.contains(where: \.isSimulated) }
        model.use(try XCTUnwrap(model.devices.first(where: \.isSimulated)))
        try await wait(model, "open") { model.isReady }
    }

    func testNothingOpensUntilAnInterfaceIsChosen() async throws {
        let model = try makeModel()
        try await wait(model, "listed") { !model.devices.isEmpty }
        for _ in 0..<20 { model.tick() }
        XCTAssertEqual(model.state, .closed)
        XCTAssertEqual(model.notice?.fix, .setUp)
        model.playOrStop()
        XCTAssertNotNil(model.message)
        XCTAssertFalse(model.playing)
    }

    func testTheInterfaceAndItsLabelsAreRemembered() async throws {
        do {
            let model = try makeModel()
            try await openSimulated(model)
            XCTAssertTrue(model.simulated)
            XCTAssertFalse(model.hasHeadphones)
            model.setUse(.output(.headphones), channel: 1)
            model.setUse(.input(.mic), channel: 0)
            try await wait(model, "labelled") { model.hasHeadphones && model.inputKind(0) == .mic }
            try await wait(model, "saved and reopened") {
                model.isReady
                    && FileManager.default.fileExists(atPath: self.labelFile.path)
            }
            XCTAssertNil(model.message)
        }
        let model = try makeModel()
        try await wait(model, "opened by itself") { model.isReady }
        XCTAssertEqual(model.outputRole(1), .headphones)
        XCTAssertEqual(model.outputRole(0), .unknown)
        XCTAssertEqual(model.inputKind(0), .mic)
        XCTAssertEqual(model.channelName(1, input: false), "Output 2")
    }

    func testSpeakersAreOnlyCalledOnOnceTheirOutputIsKnown() async throws {
        let model = try makeModel()
        try await openSimulated(model)
        try await wait(model, "unlabelled") { model.speakerState == "Speakers not set" }
        model.setUse(.output(.speakers), channel: 0)
        try await wait(model, "labelled") { model.isReady && model.outputRole(0) == .speakers }
        try await wait(model, "on") { model.speakerState == "Speakers on" }
    }

    func testLabelsThatCannotBeReadAreNotWrittenOver() async throws {
        try FileManager.default.createDirectory(
            at: labelFile.deletingLastPathComponent(), withIntermediateDirectories: true)
        let damaged = Data("not a label file".utf8)
        try damaged.write(to: labelFile)
        let model = try makeModel()
        try await openSimulated(model)
        XCTAssertNotNil(model.message)
        model.setUse(.output(.headphones), channel: 0)
        for _ in 0..<50 {
            model.tick()
            try await Task.sleep(nanoseconds: 2_000_000)
        }
        XCTAssertEqual(try Data(contentsOf: labelFile), damaged)
        XCTAssertFalse(model.hasHeadphones)
    }

    func testPlayingMovesTheBarsAndIsHeardInTheHeadphonesOnly() async throws {
        let model = try makeModel()
        try await openSimulated(model)
        XCTAssertTrue(model.press(.space, typing: false))
        try await wait(model, "bar 1 beat 2") { model.position == SongPosition(beats: 1) }
        XCTAssertEqual(model.level.lit, 0, "the click reached an output that is not headphones")
        XCTAssertTrue(model.playing)
        XCTAssertTrue(model.press(.space, typing: false))
        try await wait(model, "stopped") { !model.playing }
        model.goToStart()
        try await wait(model, "back at the start") { model.position == SongPosition(beats: 0) }

        model.setUse(.output(.headphones), channel: 0)
        try await wait(model, "reopened") { model.hasHeadphones && model.isReady }
        model.playOrStop()
        try await wait(model, "the click") { model.level.verdict == .good }
        XCTAssertNil(model.message)
    }

    func testHearingAnInputEndsWhenItIsRelabelled() async throws {
        let model = try makeModel()
        try await openSimulated(model)
        model.setHeard(true, input: 3)
        try await wait(model, "heard") { model.heard == [3] }
        model.setHeard(false, input: 3)
        try await wait(model, "not heard") { model.heard.isEmpty }
        model.setHeard(true, input: 3)
        try await wait(model, "heard again") { model.heard == [3] }
        model.setUse(.input(.mic), channel: 3)
        try await wait(model, "relabelled and off") { model.inputKind(3) == .mic && model.heard.isEmpty }
    }

    func testKeysReachThePaletteFirst() async throws {
        let model = try makeModel()
        XCTAssertFalse(model.press(.enter, typing: false))
        XCTAssertFalse(model.press(.space, typing: true))
        model.togglePalette()
        XCTAssertFalse(model.press(.space, typing: true), "a space cannot be typed")
        model.palette?.query = "edit bass"
        XCTAssertTrue(model.press(.enter, typing: true))
        XCTAssertNil(model.palette)
        XCTAssertEqual(model.lens, .sculpt)
        XCTAssertEqual(model.selectedPart, .bass)
        model.togglePalette()
        XCTAssertTrue(model.press(.escape, typing: true))
        XCTAssertNil(model.palette)
        XCTAssertEqual(model.lens, .sculpt)
    }

    func testEveryCommandDoesSomething() async throws {
        let model = try makeModel()
        try await openSimulated(model)
        for command in Command.all {
            model.lens = .track
            model.settingUp = false
            let before = (model.lens, model.reverb, model.toneFolded, model.settingUp)
            model.run(command)
            switch command.action {
            case .playOrStop:
                try await wait(model, "playing") { model.playing }
            case .toStart:
                try await wait(model, "bar 1") { model.position.bar == 1 }
            case .go(let lens):
                XCTAssertEqual(model.lens, lens)
            default:
                let after = (model.lens, model.reverb, model.toneFolded, model.settingUp)
                XCTAssertFalse(before == after, command.title)
            }
        }
    }
}
