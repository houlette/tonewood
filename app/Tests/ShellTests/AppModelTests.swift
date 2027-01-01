import XCTest

#if canImport(AVFAudio)
import AVFAudio
#endif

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

    private func makeModel(_ engine: Engine? = nil) throws -> AppModel {
        AppModel(
            engine: try XCTUnwrap(engine ?? Engine(simulated: true, loopback: true)),
            settings: try XCTUnwrap(UserDefaults(suiteName: suite)), labelFile: labelFile)
    }

    /// Ticks as the app does until `condition` holds.
    private func wait(
        _ model: AppModel, _ what: String, line: UInt = #line, until condition: () -> Bool
    ) async throws {
        for _ in 0..<2_000 {
            model.tick()
            if condition() { return }
            try await Task.sleep(nanoseconds: 5_000_000)
        }
        let state = "ready \(model.isReady), heard \(model.heard), bar \(model.position.bar)"
        XCTFail("never: \(what). Message: \(model.message ?? "none"); \(state)", line: line)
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

    func testAStandInPlaysWhileTheChosenDeviceIsAway() async throws {
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        settings.set("gone", forKey: "audioDevice")
        settings.set("Blue headphones", forKey: "audioDeviceName")
        let model = try makeModel()
        model.standIn = { $0.first(where: \.isSimulated) }
        try await wait(model, "opened by itself") { model.isReady }
        XCTAssertTrue(model.simulated)
        XCTAssertEqual(model.notice?.title, "Blue headphones isn't connected.")
        model.fix(.dismiss)
        XCTAssertNil(model.notice)
        XCTAssertEqual(settings.string(forKey: "audioDevice"), "gone", "it is still the chosen one")
        // Chosen by hand, it is no stand-in any more.
        try await openSimulated(model)
        XCTAssertEqual(settings.string(forKey: "audioDevice"), Engine.simulatedUID)
        XCTAssertNil(model.notice)
    }

    /// Opens this Mac's speakers, without a sound.
    func testTheMacsOwnSpeakersStandIn() async throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["TONEWOOD_MAC_AUDIO"] == "1", "uses this Mac's speakers")
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        settings.set(AudioDevice.pairUID(output: "gone", mic: "BuiltInMicrophoneDevice"), forKey: "audioDevice")
        let model = try makeModel()
        model.standIn = AudioDevice.mac
        try await wait(model, "opened by itself") { model.isReady }
        XCTAssertEqual(model.output?.uid, "BuiltInSpeakerDevice")
        try await wait(model, "labelled") { model.hasOnlySpeakers && model.isReady }
        XCTAssertNil(model.mic)
        XCTAssertEqual(model.notice?.title, "What you usually play through isn't connected.")
        XCTAssertNil(model.message)
    }

    func testWithoutAChoiceTheStandInPlaysWithoutANotice() async throws {
        let model = try makeModel()
        model.standIn = { $0.first(where: \.isSimulated) }
        try await wait(model, "opened by itself") { model.isReady }
        XCTAssertNil(model.notice)
        XCTAssertNil(UserDefaults(suiteName: suite)?.string(forKey: "audioDevice"))
    }

    func testOutputsAreSetInPairsAndInputsNamed() async throws {
        let model = try makeModel()
        try await openSimulated(model)
        let outputs = try XCTUnwrap(model.device?.outputs)
        XCTAssertEqual(model.outputGroups.first, [0, 1])
        XCTAssertEqual(model.outputGroups.flatMap { $0 }, Array(0..<outputs))
        model.setUse(.output(.headphones), channels: [0, 1])
        try await wait(model, "both") { model.outputRole(0) == .headphones && model.outputRole(1) == .headphones }
        XCTAssertEqual(model.outputGroups.first, [0, 1])
        model.setUse(.output(.speakers), channel: 1)
        try await wait(model, "apart") { model.outputGroups.prefix(2) == [[0], [1]] }
        let simulated = try XCTUnwrap(model.output)
        XCTAssertEqual(model.whatItFeeds(simulated), "Speakers and Headphones")

        model.setUse(.input(.mic), channel: 0)
        model.setName("  Vocal mic ", input: 0)
        try await wait(model, "named") { model.channelName(0, input: true) == "Vocal mic" }
        XCTAssertEqual(model.inputKind(0), .mic)
        model.setName(" ", input: 0)
        try await wait(model, "by number") { model.channelName(0, input: true) == "Input 1" }
        try await wait(model, "ready") { model.isReady }
        XCTAssertNil(model.message)
    }

    func testSpeakersAreOnlyCalledOnOnceTheirOutputIsKnown() async throws {
        let model = try makeModel()
        try await openSimulated(model)
        try await wait(model, "unlabelled") { model.speakerState == "Speakers not set" }
        model.setUse(.output(.speakers), channel: 0)
        try await wait(model, "labelled") { model.isReady && model.outputRole(0) == .speakers }
        try await wait(model, "on") { model.speakerState == "Speakers on" }
    }

    /// The click goes to the first output, and so into the first input.
    func testTheMeterShowsOnlyTheInputsToRecord() async throws {
        let model = try makeModel()
        try await openSimulated(model)
        model.setUse(.output(.headphones), channel: 0)
        try await wait(model, "headphones") { model.hasHeadphones && model.isReady }
        model.setRecordInputs([1])
        try await wait(model, "the second input") { model.recordInputs == [1] && model.isReady }
        model.playOrStop()
        try await wait(model, "the click") { model.inputLevels.first.map { $0.lit > 0 } == true }
        XCTAssertEqual(model.inputLevels.count, Int(model.device?.inputs ?? 0))
        XCTAssertEqual(model.level.lit, 0, "another input's level")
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
        try await wait(model, "bar 1 beat 2") { model.position == SongPosition(bar: 1, beat: 2) }
        XCTAssertEqual(model.level.lit, 0, "the click reached an output that is not headphones")
        XCTAssertTrue(model.playing)
        XCTAssertTrue(model.press(.space, typing: false))
        try await wait(model, "stopped") { !model.playing }
        model.goToStart()
        try await wait(model, "back at the start") { model.position == SongPosition(bar: 1, beat: 1) }

        model.setUse(.output(.headphones), channel: 0)
        try await wait(model, "reopened") { model.hasHeadphones && model.isReady }
        model.playOrStop()
        try await wait(model, "the click") { model.level.verdict == .good }
        XCTAssertNil(model.message)
    }

    #if canImport(AVFAudio)
    /// On the Mac's own mic and speakers. Only if asked for, as it uses the mic:
    /// `TONEWOOD_MAC_AUDIO=1 swift test --filter OwnMic`. The recording is deleted.
    func testATakeWithTheMacsOwnMicPlaysOnItsSpeakers() async throws {
        guard ProcessInfo.processInfo.environment["TONEWOOD_MAC_AUDIO"] == "1" else {
            throw XCTSkip("TONEWOOD_MAC_AUDIO is not 1")
        }
        let model = try makeModel(try XCTUnwrap(Engine(simulated: false)))
        try await wait(model, "listed") { !model.devices.isEmpty }
        guard let speakers = model.devices.first(where: { $0.uid == "BuiltInSpeakerDevice" }),
            let mic = model.devices.first(where: { $0.uid == "BuiltInMicrophoneDevice" })
        else { throw XCTSkip("this Mac has no speakers and mic of its own") }
        model.use(speakers)
        try await wait(model, "speakers open") { model.isReady }
        XCTAssertTrue(model.hasNoInputs)
        model.use(mic: mic)
        try await wait(model, "joined") { model.isReady && model.mic == mic }
        model.setUse(.input(.mic), channel: 0)
        try await wait(model, "a mic") { model.isReady && model.inputKind(0) == .mic }
        for channel in 0..<speakers.outputs {
            model.setUse(.output(.speakers), channel: Int(channel))
            try await wait(model, "speakers") { model.isReady && model.outputRole(Int(channel)) == .speakers }
        }
        try await wait(model, "speakers on") { model.speakerState == "Speakers on" }

        model.newSong(at: try songURL("Own mic"))
        try await wait(model, "a song") { model.song != nil && model.isReady }
        model.recordOrStop()
        try await wait(model, "recording") { model.recording == .on && model.position.beat > 2 }
        XCTAssertEqual(model.speakerState, "Speakers off", "the mic would hear them")
        model.recordOrStop()
        try await wait(model, "recorded") { model.recording == .off }
        XCTAssertEqual(model.song?.takes.count, 1, model.message ?? "none")
        try await wait(model, "its outline") { model.outlinesRead >= 1 }
        XCTAssertGreaterThan(try loudest(inTakeOf: model), 0, "silent: may the terminal use the mic?")
        try await wait(model, "speakers on again") { model.speakerState == "Speakers on" }
        model.goToStart()
        model.playOrStop()
        try await wait(model, "playing") { model.playing && model.position.beat > 1 }
        model.playOrStop()
        try await wait(model, "stopped") { !model.playing }
        XCTAssertNil(model.notice)
    }
    #endif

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
        XCTAssertEqual(model.part.name, "Bass")
        model.togglePalette()
        XCTAssertTrue(model.press(.escape, typing: true))
        XCTAssertNil(model.palette)
        XCTAssertEqual(model.lens, .sculpt)
    }

    func testEveryCommandDoesSomething() async throws {
        let model = try makeModel()
        try await openSimulated(model)
        var asked: [AppModel.FileQuestion] = []
        model.ask = { asked.append($0) }
        model.newSong(at: try songURL("Every"))
        try await wait(model, "a song") { model.song != nil }
        model.setTempo("90")
        for command in Command.all(parts: model.parts) {
            model.lens = .track
            model.settingUp = false
            let before = (model.lens, model.reverb, model.toneFolded != model.takesFolded, model.settingUp)
            model.run(command)
            switch command.action {
            case .newSong:
                XCTAssertEqual(asked, [.newSong])
            case .openSong:
                XCTAssertEqual(asked, [.newSong, .openSong])
            case .songSettings:
                XCTAssertTrue(model.showsSongSettings)
            case .undo:
                XCTAssertEqual(model.song?.tempo, "120")
            case .redo:
                XCTAssertEqual(model.song?.tempo, "90")
            case .edit(let part):
                XCTAssertEqual(model.selectedPart, part)
            case .playOrStop:
                try await wait(model, "playing") { model.playing }
            case .record:
                try await wait(model, "recording") {
                    model.recording == .on && model.position != SongPosition(bar: 1, beat: 1)
                }
                model.run(command)
                try await wait(model, "recorded") { model.recording == .off }
                XCTAssertEqual(model.song?.takes.count, 1)
            case .retake:
                try await wait(model, "recording again") { model.recording == .on && model.position.beat > 1 }
                model.recordOrStop()
                try await wait(model, "recorded again") { model.recording == .off }
                XCTAssertEqual(model.song?.takes.count, 2)
                XCTAssertEqual(model.song?.clips.count, 1)
            case .keepPlayed:
                try await wait(model, "kept or not") { !model.keeping }
                XCTAssertTrue(model.message?.hasPrefix("Nothing to keep: Input 1") ?? false, model.message ?? "none")
            case .toStart:
                try await wait(model, "bar 1") { model.position.bar == 1 }
            case .nextSection, .previousSection:
                XCTAssertEqual(model.message, "This song has no sections.")
            case .typedKeys:
                XCTAssertNotNil(model.typedKeys)
                model.run(command)
                XCTAssertNil(model.typedKeys)
            case .forgetBars:
                XCTAssertEqual(model.message, "No bars are chosen.")
            case .repeatBars:
                XCTAssertTrue(model.message?.hasPrefix("Choose some bars") ?? false, model.message ?? "none")
            case .section, .choose:
                XCTFail("this song has none")
            case .mute(let id, let on):
                XCTAssertEqual(model.parts.first { $0.id == id }?.muted, on, command.title)
            case .solo(let id, let on):
                XCTAssertEqual(model.parts.first { $0.id == id }?.solo, on, command.title)
            case .louder(let id):
                XCTAssertEqual(model.parts.first { $0.id == id }?.level, 1, command.title)
            case .quieter(let id):
                XCTAssertEqual(model.parts.first { $0.id == id }?.level, 0, command.title)
            case .step(let id, let step):
                let part = try XCTUnwrap(model.parts.first { $0.id == id })
                // Each is taken back by the next, except forward from the front.
                let places: [StageStep: [Double]] = [.left: [-5, 0], .right: [0, 0], .closer: [0, 0], .back: [0, 5]]
                XCTAssertEqual([part.pan, part.distance], places[step], command.title)
            case .room(let room):
                XCTAssertEqual(model.room, room)
                XCTAssertEqual(model.lens, .stage)
            case .fadeOut:
                XCTAssertEqual(model.lens, .stage)
            case .nudge(let how):
                // Changed, or told why not.
                XCTAssertTrue(model.message != nil || model.recordingHere != nil || how == .takeOut, command.title)
            case .newArrangement:
                XCTAssertEqual(model.arrangement?.name, "B")
            case .addSection(let kind):
                XCTAssertTrue(model.sections.last?.name.hasPrefix(kind.rawValue) ?? false, command.title)
            case .announce(let cues):
                XCTAssertEqual(model.sectionCues, cues)
            case .go(let lens):
                XCTAssertEqual(model.lens, lens)
            default:
                let after = (model.lens, model.reverb, model.toneFolded != model.takesFolded, model.settingUp)
                XCTAssertFalse(before == after, command.title)
            }
        }
    }

    func testTheVoiceSaysEachNameOnceAndTheChoiceIsRemembered() async throws {
        let model = try makeModel()
        var asked: [String] = []
        var answers: [@MainActor ([Float], Double) -> Void] = []
        model.speak = {
            asked.append($0)
            answers.append($1)
        }
        try await openSimulated(model)
        model.newSong(at: try songURL("Announced"))
        try await wait(model, "a song") { model.song != nil }
        model.setSectionCues(.voice)
        XCTAssertEqual(asked, [], "there is nothing to announce")
        model.add(.verse)
        model.add(.chorus)
        try await wait(model, "sections") { model.sections.count == 2 }
        let names = model.sections.map(\.name)
        XCTAssertEqual(Set(asked), Set(names + (2...12).map(String.init)))
        XCTAssertEqual(asked.count, 13)
        // One that worked, and one that did not.
        answers[0]([Float](repeating: 0.1, count: 4_000), 22_050)
        answers[1]([], 0)
        model.add(.verse)
        try await wait(model, "a third") { model.sections.count == 3 }
        XCTAssertEqual(asked.count, 14)
        XCTAssertNil(model.message)
        XCTAssertEqual(try makeModel().sectionCues, .voice)
        model.setSectionCues(.none)
        XCTAssertEqual(try makeModel().sectionCues, .none)
    }

    // MARK: Songs

    private func songURL(_ name: String) throws -> URL {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder.appendingPathComponent("\(name).songproj")
    }

    func testASongIsMadeChangedAndOpenedAgain() async throws {
        let url = try songURL("Coyote Creek")
        do {
            let model = try makeModel()
            model.openLastSong()
            XCTAssertFalse(model.waitingForDisk, "there is no last song")
            model.setTitle("x")
            XCTAssertNotNil(model.message, "nothing to change yet")
            model.newSong(at: url)
            try await wait(model, "made") { model.song != nil }
            XCTAssertEqual(model.song?.title, "Coyote Creek")
            XCTAssertEqual(model.parts, BandPart.ofNewSong)
            XCTAssertNil(model.undoLabel)
            model.setTitle("  Coyote Creek ")
            XCTAssertNil(model.undoLabel, "the same title is no change")
            model.edit(.key(tonic: "G", mode: "major"))
            model.setTempo("92,5")
            model.edit(.timeSignature(.init(beats: 3, unit: 4)))
            model.setTitle("Coyote “Creek” \\ Zoë")
            XCTAssertEqual(model.undoLabel, "Title changed")
            model.undo()
            XCTAssertEqual(model.redoLabel, "Title changed")
            XCTAssertEqual(model.song?.summary, "G major · 92.5 BPM · 3/4")
            model.setTempo("fast")
            XCTAssertEqual(model.message, "A tempo is a number from 20 to 400.")
            try await wait(model, "saved") { model.saveState == .saved }
            // Quit without closing: every change is on disk already.
        }
        let model = try makeModel()
        XCTAssertEqual(model.recentSongs.map(\.path), [url.path])
        model.openLastSong()
        try await wait(model, "opened again") { model.song != nil }
        XCTAssertEqual(model.song?.summary, "G major · 92.5 BPM · 3/4")
        model.redo()
        XCTAssertEqual(model.song?.title, "Coyote “Creek” \\ Zoë")
    }

    func testTheClickAndTheBarsFollowTheSong() async throws {
        let model = try makeModel()
        try await openSimulated(model)
        model.newSong(at: try songURL("Waltz"))
        try await wait(model, "made") { model.song != nil }
        model.edit(.timeSignature(.init(beats: 3, unit: 4)))
        model.setTempo("400")
        XCTAssertEqual(model.beatsInBars, [Int](repeating: 3, count: 13))
        model.playOrStop()
        // Bar 3 of 4/4 at 120 would take 4 seconds, not 0.9.
        let start = Date()
        try await wait(model, "bar 3") { model.position.bar == 3 }
        XCTAssertLessThan(Date().timeIntervalSince(start), 3)
        XCTAssertLessThanOrEqual(model.position.beat, 3)
        model.undo()
        model.undo()
        XCTAssertEqual(model.beatsInBars, [Int](repeating: 4, count: 13))
        // Another song starts from its beginning, stopped.
        model.newSong(at: try songURL("Next"))
        try await wait(model, "the next song") {
            model.song?.title == "Next" && !model.playing && model.position == SongPosition(bar: 1, beat: 1)
        }
    }

    func testSongsAreSwitchedAndRememberedInOrder() async throws {
        let (a, b) = (try songURL("A"), try songURL("B"))
        let model = try makeModel()
        model.newSong(at: a)
        // Asked for while the first is still being made.
        model.openSong(at: b)
        try await wait(model, "tried both") { model.song != nil && !model.waitingForDisk }
        XCTAssertEqual(model.song?.title, "A", "a song that isn't there replaced the open one")
        XCTAssertNotNil(model.message)
        model.newSong(at: b)
        try await wait(model, "B") { model.song?.title == "B" }
        model.openSong(at: a)
        try await wait(model, "A again") { model.song?.title == "A" }
        XCTAssertEqual(model.recentSongs.map(\.lastPathComponent), ["A.songproj", "B.songproj"])
        model.newSong(at: b)
        XCTAssertFalse(model.waitingForDisk, "a song was about to be written over")
        XCTAssertEqual(model.song?.title, "A")
        try FileManager.default.removeItem(at: b)
        XCTAssertEqual(try makeModel().recentSongs.map(\.lastPathComponent), ["A.songproj"])
    }

    func testSongsThatCannotBeOpenedSayWhy() async throws {
        let model = try makeModel()
        let holder = try makeModel()
        let used = try songURL("Used")
        holder.newSong(at: used)
        try await wait(holder, "made") { holder.song != nil }
        func why(_ url: URL) async throws -> String {
            model.openSong(at: url)
            try await wait(model, "tried") { !model.waitingForDisk }
            XCTAssertNil(model.song)
            return model.message ?? ""
        }
        var said = try await why(used)
        XCTAssertTrue(said.contains("already open"), said)
        let damaged = try songURL("Damaged")
        try FileManager.default.createDirectory(at: damaged, withIntermediateDirectories: true)
        try Data("{".utf8).write(to: damaged.appendingPathComponent("project.json"))
        said = try await why(damaged)
        XCTAssertTrue(said.contains("damaged"), said)
        try Data(#"{"format_version": 99}"#.utf8).write(to: damaged.appendingPathComponent("project.json"))
        said = try await why(damaged)
        XCTAssertTrue(said.contains("newer"), said)
        XCTAssertEqual(model.recentSongs, [])
    }

    func testChangesThatCannotBeSavedAreNotLostSilently() async throws {
        let url = try songURL("Full disk")
        let model = try makeModel()
        try await openSimulated(model)
        model.newSong(at: url)
        try await wait(model, "made") { model.song != nil }
        // A file where the journal's folder goes makes saving fail.
        let (journal, aside) = (url.appendingPathComponent("journal"), folder.appendingPathComponent("aside"))
        try FileManager.default.moveItem(at: journal, to: aside)
        try Data().write(to: journal)
        model.save()
        try await wait(model, "failed") { model.notice?.fix == .saveAgain }
        model.setTempo("90")
        XCTAssertEqual(model.song?.tempo, "120", "changed, though it can't be saved")
        // Nothing is lost, as every change made is still on disk.
        var lost: String?? = nil
        model.finish { lost = $0 }
        try await wait(model, "answered") { lost != nil }
        XCTAssertEqual(lost, .some(nil))

        try FileManager.default.removeItem(at: journal)
        try FileManager.default.moveItem(at: aside, to: journal)
        model.fix(.saveAgain)
        try await wait(model, "saved") { model.saveState == .saved && model.notice == nil }
        model.setTempo("90")
        XCTAssertEqual(model.song?.tempo, "90")
    }

    func testMissingRecordingsAreReported() async throws {
        let url = try songURL("Lost take")
        do {
            let model = try makeModel()
            model.newSong(at: url)
            try await wait(model, "made") { model.song != nil }
            var saved = false
            model.finish { saved = $0 == nil }
            try await wait(model, "saved") { saved }
        }
        let project = url.appendingPathComponent("project.json")
        var text = try String(contentsOf: project, encoding: .utf8)
        text = text.replacingOccurrences(
            of: #""takes": []"#,
            with: #""takes": [{"id": 3000, "file": "Audio/Lead 1.wav", "name": "Lead 1", "frames": 9, "sample_rate": 48000, "channels": 1}]"#
        ).replacingOccurrences(of: #""next_id": 8"#, with: #""next_id": 3001"#)
        try Data(text.utf8).write(to: project)
        try? FileManager.default.removeItem(at: url.appendingPathComponent("journal"))
        let model = try makeModel()
        try await openSimulated(model)
        model.openSong(at: url)
        try await wait(model, "opened") { model.song != nil }
        XCTAssertEqual(model.notice?.title, "A recording is missing.")
        XCTAssertEqual(model.notice?.detail, "Audio/Lead 1.wav")
        model.fix(.dismiss)
        XCTAssertNil(model.notice)
    }

    /// A song file with one recording per rate, each two seconds of a steady
    /// level, on the first part from the start.
    private func recordedSong(_ name: String, rates: [Int]) async throws -> URL {
        let url = try songURL(name)
        do {
            let model = try makeModel()
            model.newSong(at: url)
            try await wait(model, "made") { model.song != nil }
            var saved = false
            model.finish { saved = $0 == nil }
            try await wait(model, "saved") { saved }
        }
        var takes: [String] = []
        var clips: [String] = []
        let pool = url.appendingPathComponent("Audio")
        try FileManager.default.createDirectory(at: pool, withIntermediateDirectories: true)
        for (index, rate) in rates.enumerated() {
            let (take, frames) = (3000 + 2 * index, 2 * rate)
            try wav(rate: rate, frames: frames).write(to: pool.appendingPathComponent("Take \(take).wav"))
            takes.append(
                #"{"id": \#(take), "file": "Audio/Take \#(take).wav", "name": "Take \#(take)", "frames": \#(frames), "sample_rate": \#(rate), "channels": 1}"#)
            clips.append(
                #"{"id": \#(take + 1), "part": 1, "take": \#(take), "at": {"tick": 0}, "source_offset_frames": 0, "length_frames": \#(frames), "fade_in_frames": 0, "fade_out_frames": 0, "gain_centi_db": 0}"#)
        }
        let project = url.appendingPathComponent("project.json")
        var text = try String(contentsOf: project, encoding: .utf8)
        for (from, to) in [
            (#""takes": []"#, #""takes": [\#(takes.joined(separator: ","))]"#),
            (#""clips": []"#, #""clips": [\#(clips.joined(separator: ","))]"#),
            (#""next_id": 8"#, #""next_id": 4000"#),
        ] {
            XCTAssertTrue(text.contains(from), from)
            text = text.replacingOccurrences(of: from, with: to)
        }
        try Data(text.utf8).write(to: project)
        try? FileManager.default.removeItem(at: url.appendingPathComponent("journal"))
        return url
    }

    /// 24-bit mono at a quarter of full scale.
    private func wav(rate: Int, frames: Int) -> Data {
        var data = Data()
        func put(_ text: String) { data.append(contentsOf: text.utf8) }
        func put(_ value: Int, bytes: Int) {
            for byte in 0..<bytes { data.append(UInt8(value >> (8 * byte) & 0xFF)) }
        }
        put("RIFF")
        put(36 + 3 * frames, bytes: 4)
        put("WAVEfmt ")
        for (value, bytes) in [(16, 4), (1, 2), (1, 2), (rate, 4), (3 * rate, 4), (3, 2), (24, 2)] {
            put(value, bytes: bytes)
        }
        put("data")
        put(3 * frames, bytes: 4)
        for _ in 0..<frames { put(1 << 21, bytes: 3) }
        return data
    }

    func testRecordingsAreHeardAtTheRateTheyWereMadeAt() async throws {
        let url = try await recordedSong("Slow", rates: [44_100])
        let model = try makeModel()
        try await openSimulated(model)
        XCTAssertEqual(model.transport.sampleRate, 48_000)
        // Unlike the click, recordings go to every output.
        model.playOrStop()
        try await wait(model, "bar 1 beat 2") { model.position.beat == 2 }
        XCTAssertEqual(model.level.lit, 0)

        model.openSong(at: url)
        try await wait(model, "opened") { model.song != nil }
        try await wait(model, "at the song's rate") { model.isReady && model.transport.sampleRate == 44_100 }
        model.playOrStop()
        try await wait(model, "the recording") { model.level.verdict == .good }
        XCTAssertNil(model.notice)
        XCTAssertNil(model.message)
    }

    func testPartsAreMutedSoloedAndBalanced() async throws {
        let url = try await recordedSong("Mixed", rates: [48_000])
        let model = try makeModel()
        try await openSimulated(model)
        model.setMuted(true, model.parts[0])
        XCTAssertEqual(model.message, "Open a song first.")
        model.openSong(at: url)
        try await wait(model, "opened") { model.song != nil }
        var vocals: BandPart { model.parts[0] }
        let bass = model.parts[4]
        let timeline = Timeline(width: 1200, height: 600)
        try await wait(model, "its outline") { model.outlinesRead == 1 }
        let columns = { (strength: Float) in
            model.background(of: timeline).filter { $0.frame.z == 1 && $0.color.w == strength }.count
        }

        model.setMuted(true, vocals)
        XCTAssertEqual(vocals.soloOrMute, "Muted")
        XCTAssertEqual(model.undoLabel, "Vocals muted")
        XCTAssertEqual([columns(0.9), columns(0.27)], [0, 100], "not drawn as silent")
        model.setSolo(true, bass)
        model.setMuted(false, vocals)
        XCTAssertEqual(model.undoLabel, "Vocals unmuted")
        XCTAssertEqual(vocals.soloOrMute, "Silent: another part is solo")
        XCTAssertEqual(columns(0.9), 0)
        // Silent, and heard again without stopping.
        model.playOrStop()
        try await wait(model, "beat 2") { model.position.beat == 2 }
        XCTAssertEqual(model.level.lit, 0)
        model.run(.solo(bass.id, false))
        XCTAssertEqual(model.message, "Bass is not solo any more")
        try await wait(model, "heard") { model.level.verdict == .good }
        XCTAssertTrue(model.playing)

        // A drag with a rest in it is one step, faster than the engine takes it.
        model.holdLevel(true)
        for level in stride(from: 0.0, through: -12, by: -0.05) { model.moveLevel(of: vocals, to: level) }
        model.tick(now: Engine.hostTime + 5_000_000_000)
        model.moveLevel(of: vocals, to: -14.2)
        model.holdLevel(false)
        XCTAssertEqual(vocals.level, -14)
        XCTAssertFalse(model.message?.hasPrefix("The click") ?? false, "too many edits at once")
        model.holdLevel(true)
        model.moveLevel(of: vocals, to: -99)
        model.holdLevel(false)
        XCTAssertEqual(vocals.level, -24)
        model.undo()
        XCTAssertEqual(vocals.level, -14)
        model.undo()
        XCTAssertEqual(vocals.level, 0)
        XCTAssertEqual(model.undoLabel, "Bass solo off")
        for _ in 0..<50 { model.tick() }
        XCTAssertNil(model.notice)
    }

    func testAPartsToneIsShaped() async throws {
        let url = try await recordedSong("Toned", rates: [48_000])
        let model = try makeModel()
        try await openSimulated(model)
        XCTAssertEqual(model.tone, [], "nothing to shape yet")
        XCTAssertEqual(model.toneCurve(count: 9), [])
        model.openSong(at: url)
        try await wait(model, "opened") { model.song != nil }
        func value(_ goal: ToneGoal) -> Double? { model.tone.first { $0.id == goal }?.value }
        func effects(_ part: Int = 0) -> [Song.Effect] { model.song?.parts[part].effects ?? [] }
        XCTAssertEqual(
            model.tone.map(\.name), ["Body", "Presence", "Smoothness", "Tape warmth", "Make room for the kick"])
        XCTAssertEqual(model.toneCurve(count: 9), [Double](repeating: 0, count: 9))
        XCTAssertEqual(model.toneSummary, "")
        model.playOrStop()
        try await wait(model, "playing") { model.playing }

        // Out of order, and each in its place. A drag is one step, though it
        // first adds an effect.
        func drag(_ goal: ToneGoal, through values: [Double]) {
            model.holdLevel(true)
            for value in values { model.moveTone(goal, to: value) }
            model.holdLevel(false)
        }
        drag(.tape, through: Array(stride(from: 0, through: 40, by: 0.5)))
        drag(.glue, through: [10, 55])
        drag(.body, through: [-1, -2.9, -99])
        drag(.detail, through: [3])
        XCTAssertEqual(effects().map(\.kind), ["eq", "compressor", "saturation"])
        XCTAssertEqual(effects()[0].bands?.map(\.gainCentiDb), [-600, 300])
        XCTAssertEqual(effects()[0].bands?.map(\.frequencyCentiHz), [22_000, 400_000])
        XCTAssertEqual(effects().dropFirst().map(\.blend), [550, 400])
        XCTAssertEqual(
            model.toneSummary, "Body −6.0 dB · Presence +3.0 dB · Smoothness 55% · Tape warmth 40%")
        let curve = model.toneCurve(count: 160)
        XCTAssertEqual(curve.min() ?? 0, -6, accuracy: 0.1)
        XCTAssertEqual(curve.max() ?? 0, 3, accuracy: 0.1)
        XCTAssertEqual(model.undoLabel, "Vocals presence changed")
        XCTAssertTrue(model.playing)

        for (left, values) in [
            (3, [-6.0, 0, 55, 40, 0]), (2, [0, 0, 55, 40, 0]), (1, [0, 0, 0, 40, 0]), (0, [0, 0, 0, 0, 0]),
        ] {
            model.undo()
            XCTAssertEqual(model.tone.map(\.value), values, "\(left) steps left")
        }
        XCTAssertEqual(effects(), [])
        XCTAssertNil(model.undoLabel)
        for _ in 0..<4 { model.redo() }
        XCTAssertEqual(model.tone.map(\.value), [-6, 3, 55, 40, 0])

        // Room for others, and none again.
        model.selectedPart = model.parts[1].id
        XCTAssertEqual(model.tone.map(\.value), [0, 0, 0, 0, 0, 0], "another part's tone is its own")
        drag(.room(.vocal), through: [70])
        XCTAssertEqual(value(.room(.vocal)), 60)
        XCTAssertEqual(
            model.song?.parts[1].makeRoom, [Song.MakeRoom(key: model.parts[0].id, band: "vocal", amount: 600)])
        XCTAssertEqual(model.undoLabel, "Acoustic Guitars make room for Vocals changed")
        drag(.room(.vocal), through: [0])
        XCTAssertNil(model.song?.parts[1].makeRoom)
        // The arrow keys move by less than a step.
        model.moveTone(.detail, to: 0.1)
        XCTAssertEqual(value(.detail), 0.5)
        for _ in 0..<50 { model.tick() }
        XCTAssertNil(model.notice)
        XCTAssertEqual(model.message, "Done again: Vocals presence changed", "nothing went wrong since")
    }

    func testAPartsInstrumentIsChosenAndAdjusted() async throws {
        let url = try await recordedSong("Instruments", rates: [48_000])
        let model = try makeModel()
        try await openSimulated(model)
        XCTAssertFalse(model.choose(instrument: .organ), "no song yet")
        XCTAssertEqual(model.editor, .takes)
        model.openSong(at: url)
        try await wait(model, "opened") { model.song != nil }
        XCTAssertNil(model.undoLabel)
        XCTAssertEqual(model.editor, .takes, "vocals are sung")
        model.selectedPart = try XCTUnwrap(model.parts.first(where: \.isForKeys)).id
        XCTAssertEqual(model.editor, .instrument)
        XCTAssertNil(model.instrument)
        func value(_ name: String) -> Double? { model.instrument?.controls.first { $0.id == name }?.value }
        func text(_ name: String) -> String? { model.instrument?.controls.first { $0.id == name }?.text }
        model.playOrStop()
        try await wait(model, "playing") { model.playing }

        XCTAssertTrue(model.choose(instrument: .organ))
        XCTAssertEqual(model.undoLabel, "Keys / Organ: organ")
        XCTAssertEqual(model.instrument?.drawbars.map(\.value), [8, 8, 8, 0, 0, 0, 0, 0, 0])
        XCTAssertEqual(model.instrument?.speaker, .chorale)
        for speaker in [OrganSpeaker.tremolo, .off, .brake, .chorale, .tremolo] {
            XCTAssertTrue(model.set(speaker: speaker))
            XCTAssertEqual(model.instrument?.speaker, speaker)
        }
        XCTAssertEqual(model.undoLabel, "Keys / Organ organ speaker changed")
        // Percussion and vibrato, each a step of its own.
        XCTAssertEqual(model.instrument?.percussion, .off)
        XCTAssertFalse(model.set(.soft, true), "there is no percussion to soften")
        let last = try XCTUnwrap(model.instrument?.drawbars.last)
        XCTAssertEqual(model.instrument?.isSilenced(last), false)
        for percussion in [OrganPercussion.third, .second, .off, .third] {
            XCTAssertTrue(model.set(percussion: percussion))
            XCTAssertEqual(model.instrument?.percussion, percussion)
            XCTAssertEqual(model.instrument?.isSilenced(last), percussion != .off)
        }
        XCTAssertEqual(model.undoLabel, "Keys / Organ organ percussion changed")
        for touch in PercussionTouch.allCases {
            for on in [true, false, true] {
                XCTAssertTrue(model.set(touch, on))
                XCTAssertEqual(model.instrument?.has(touch), on)
            }
        }
        XCTAssertEqual(model.instrument?.settings?["percussion_harmonic"], .text("third"))
        XCTAssertEqual(model.instrument?.vibrato, .off)
        for vibrato in OrganVibrato.allCases {
            XCTAssertTrue(model.set(vibrato: vibrato))
            XCTAssertEqual(model.instrument?.vibrato, vibrato)
        }
        XCTAssertEqual(model.undoLabel, "Keys / Organ organ vibrato changed")
        model.undo()
        XCTAssertEqual(model.instrument?.vibrato, .c2)
        XCTAssertEqual(model.instrument?.speaker, .tremolo)
        // One drag is one step, however far it goes.
        model.holdLevel(true)
        for value in [1, 5, 99, 6] { model.pull(drawbar: 8, to: value) }
        model.holdLevel(false)
        XCTAssertEqual(model.instrument?.settings?["upper"], .text("888000006"))
        XCTAssertEqual(model.undoLabel, "Keys / Organ 1′ drawbar changed")
        model.holdLevel(true)
        for value in stride(from: 1.0, through: 40, by: 0.5) { model.moveInstrument("drive", to: value) }
        model.holdLevel(false)
        XCTAssertEqual(value("drive"), 40)
        XCTAssertEqual(text("drive"), "40%")
        XCTAssertEqual(model.undoLabel, "Keys / Organ organ drive changed")
        model.undo()
        XCTAssertEqual(value("drive"), 0)
        model.undo()
        XCTAssertEqual(model.instrument?.drawbars.map(\.value), [8, 8, 8, 0, 0, 0, 0, 0, 0])
        XCTAssertEqual(model.instrument?.speaker, .tremolo)
        XCTAssertFalse(model.start(from: .pad), "it is no synth")
        XCTAssertFalse(model.set(pianoModel: .reed))
        XCTAssertEqual(model.instrument?.kind, "organ")

        model.choose(instrument: .electricPiano)
        XCTAssertEqual(model.instrument?.pianoModel, .tine)
        XCTAssertNil(model.instrument?.speaker)
        XCTAssertNil(model.instrument?.percussion)
        XCTAssertFalse(model.set(percussion: .second), "it is no organ")
        XCTAssertFalse(model.set(vibrato: .c3))
        XCTAssertEqual(model.instrument?.drawbars, [])
        model.set(pianoModel: .reed)
        XCTAssertEqual(model.instrument?.pianoModel, .reed)
        XCTAssertEqual(model.instrument?.settings?["pan"], .on(false))
        model.moveInstrument("tremolo_milli_hz", to: 6.26)
        XCTAssertEqual(text("tremolo_milli_hz"), "6.3 Hz")

        model.choose(instrument: .synth)
        XCTAssertEqual(text("cutoff_centi_hz"), "4.0 kHz")
        model.moveInstrument("level_centi_db", to: -6)
        XCTAssertTrue(model.start(from: .pad))
        XCTAssertEqual(text("cutoff_centi_hz"), "900 Hz")
        XCTAssertEqual(text("release_us"), "2.5 s")
        XCTAssertEqual(value("level_centi_db"), -6, "the volume stays")
        XCTAssertEqual(model.instrument?.settings?["unison_voices"], .number(3))
        // Every slider reaches both of its ends, and the engine takes them.
        for kind in InstrumentKind.allCases {
            model.choose(instrument: kind)
            for control in model.instrument?.controls ?? [] {
                for end in [control.range.upperBound, control.range.lowerBound] {
                    model.moveInstrument(control.id, to: end)
                    XCTAssertEqual(value(control.id) ?? .nan, end, accuracy: 1e-9, "\(kind) \(control.name)")
                }
            }
        }
        // The arrow keys move by less than a step.
        let was = try XCTUnwrap(value("cutoff_centi_hz"))
        model.moveInstrument("cutoff_centi_hz", to: was + 0.1)
        XCTAssertEqual(value("cutoff_centi_hz") ?? 0, was + 0.5, accuracy: 1e-9)

        XCTAssertTrue(model.choose(instrument: nil))
        XCTAssertNil(model.instrument)
        XCTAssertEqual(model.undoLabel, "Keys / Organ: no instrument")
        for _ in 0..<50 { model.tick() }
        XCTAssertTrue(model.playing)
        XCTAssertNil(model.notice)
        XCTAssertEqual(model.message, "Undone: Keys / Organ 1′ drawbar changed", "nothing went wrong since")
    }

    func testInstrumentsAreChosenInWords() async throws {
        let model = try makeModel()
        model.run(.instrument(.choose(.organ)))
        XCTAssertEqual(model.message, "Open a song first.")
        model.newSong(at: try songURL("Words"))
        try await wait(model, "a song") { model.song != nil }
        func run(_ typed: String) throws {
            var palette = Palette(parts: model.parts)
            palette.query = typed
            model.run(try XCTUnwrap(palette.chosen, typed))
        }
        model.lens = .write
        try run("speaker tremolo")
        XCTAssertEqual(model.message, "Vocals isn't played by an organ. Choose that first.")
        XCTAssertEqual(model.lens, .sculpt)
        XCTAssertEqual(model.editor, .instrument)
        model.selectedPart = model.parts[4].id
        XCTAssertEqual(model.editor, .takes, "what was asked for was about another part")
        try run("play with a synth")
        XCTAssertEqual(model.message, "Bass is played by a synth.")
        try run("start from bass")
        XCTAssertEqual(model.message, "Synth: the bass sound.")
        XCTAssertEqual(model.undoLabel, "Bass: bass sound")
        try run("play with organ")
        try run("organ speaker brake")
        XCTAssertEqual(model.instrument?.speaker, .brake)
        try run("percussion soft")
        XCTAssertEqual(model.message, "The organ's percussion is off. Choose 2nd or 3rd harmonic first.")
        try run("percussion 3rd")
        XCTAssertEqual(model.message, "Organ percussion: 3rd harmonic.")
        try run("percussion soft")
        XCTAssertEqual(model.message, "Organ percussion: soft.")
        XCTAssertEqual(model.instrument?.has(.soft), true)
        try run("vibrato c3")
        XCTAssertEqual(model.message, "Organ vibrato: C3.")
        XCTAssertEqual(model.instrument?.vibrato, .c3)
        try run("electric piano")
        try run("reeds")
        XCTAssertEqual(model.message, "Electric piano: reeds.")
        try run("take the instrument off")
        XCTAssertNil(model.instrument)
        XCTAssertEqual(model.message, "Bass has no instrument.")
        // Takes are a word away too.
        try run("fold takes")
        XCTAssertEqual(model.editor, .takes)
        XCTAssertFalse(model.takesFolded)
    }

    func testPartsAreMovedOnTheStage() async throws {
        let url = try await recordedSong("Staged", rates: [48_000])
        do {
            let model = try makeModel()
            try await openSimulated(model)
            model.openSong(at: url)
            try await wait(model, "opened") { model.song != nil }
            var bass: BandPart { model.parts[4] }
            XCTAssertEqual(bass.placeText, "Centre, at the front")
            XCTAssertEqual(model.room, .barn)
            XCTAssertFalse(model.hearsRoom)
            model.playOrStop()
            try await wait(model, "playing") { model.playing }

            // A drag both ways at once is one step, and stays on the stage.
            model.holdLevel(true)
            for percent in 0...150 { model.place(bass, pan: -Double(percent), distance: Double(percent) / 3) }
            model.holdLevel(false)
            XCTAssertEqual(bass.placeText, "Left 100, 50% back")
            XCTAssertEqual(model.song?.parts[4].pan, -1000)
            XCTAssertEqual(model.song?.parts[4].distance, 500)
            XCTAssertTrue(model.hearsRoom)
            XCTAssertTrue(model.playing)
            // The arrow keys, soon after one another.
            for step in [StageStep.right, .right, .closer] { model.move(bass, step) }
            XCTAssertEqual(bass.placeText, "Left 90, 45% back")
            model.undo()
            XCTAssertEqual(bass.placeText, "Left 100, 50% back")
            XCTAssertEqual(model.undoLabel, "Bass moved on the stage")
            model.undo()
            XCTAssertEqual(bass.placeText, "Centre, at the front")
            XCTAssertNil(model.undoLabel)
            // As far as it goes already.
            model.move(bass, .closer)
            XCTAssertNil(model.undoLabel)
            model.redo()

            model.setRoom(.plate)
            XCTAssertEqual(model.room, .plate)
            XCTAssertEqual(model.undoLabel, "Room changed to warm vocal plate")
            model.setRoom(.plate)
            model.undo()
            XCTAssertEqual(model.room, .barn)
            model.redo()
            for _ in 0..<50 { model.tick() }
            XCTAssertNil(model.notice)
            var saved = false
            model.finish { saved = $0 == nil }
            try await wait(model, "saved") { saved }
        }
        let model = try makeModel()
        model.openSong(at: url)
        try await wait(model, "opened again") { model.song != nil }
        XCTAssertEqual(model.parts[4].placeText, "Left 100, 50% back")
        XCTAssertEqual(model.room, .plate)
    }

    func testTheEndOfTheSongFadesOut() async throws {
        let model = try makeModel()
        model.setFade(bars: 8)
        XCTAssertEqual(model.message, "Open a song first.")
        model.newSong(at: try songURL("Ending"))
        try await wait(model, "made") { model.song != nil }
        model.run(.fadeOut)
        XCTAssertNil(model.fade, "there is no end to fade to")
        XCTAssertTrue(model.message?.hasPrefix("Add a section") ?? false)

        model.add(.verse)
        model.add(.outro)
        model.run(.fadeOut)
        XCTAssertEqual(model.fade, SongFade(bars: 8, shape: .smooth))
        XCTAssertEqual(model.arrangement?.fadeOut?.startTicksBeforeEnd, 8 * 4 * 960)
        model.setFade(shape: .straight)
        XCTAssertEqual(model.fade, SongFade(bars: 8, shape: .straight))
        XCTAssertEqual(model.undoLabel, "Fade-out changed")
        model.setFade(bars: 2)
        XCTAssertEqual(model.fade, SongFade(bars: 2, shape: .straight), "the shape stays")
        // An odd last bar counts as a bar.
        model.setLastBar(Song.TimeSignature(beats: 2, unit: 4), of: try XCTUnwrap(model.sections.last))
        model.setFade(bars: 4)
        XCTAssertEqual(model.arrangement?.fadeOut?.startTicksBeforeEnd, (3 * 4 + 2) * 960)
        XCTAssertEqual(model.fade?.bars, 4)
        // Each arrangement ends in its own way.
        model.addArrangement()
        model.run(.fadeOut)
        XCTAssertNil(model.fade)
        XCTAssertEqual(model.message, "The song does not fade out any more.")
        model.useNextArrangement()
        XCTAssertEqual(model.fade?.bars, 4)
        model.undo()
        model.undo()
        XCTAssertEqual(model.fade?.bars, 4, "undone")
    }

    func testLevelsAreSetFromTheKeyboard() async throws {
        let model = try makeModel()
        model.newSong(at: try songURL("Keys"))
        try await wait(model, "made") { model.song != nil }
        var drums: BandPart { model.parts[5] }
        // Less than a step still moves it by one, both ways.
        model.moveLevel(of: drums, to: 0.01)
        XCTAssertEqual(drums.level, 0.5)
        model.moveLevel(of: drums, to: 0.49)
        XCTAssertEqual(drums.level, 0)
        for _ in 0..<3 { model.run(.quieter(drums.id)) }
        XCTAssertEqual(model.message, "Drums at −3.0 dB")
        // Left alone for a second, it is set.
        var now = Engine.hostTime
        for _ in 0..<3 {
            model.tick(now: now)
            now += 600_000_000
        }
        for _ in 0..<20 { model.run(.louder(drums.id)) }
        XCTAssertEqual(drums.level, 6)
        XCTAssertEqual(model.message, "Drums at +6.0 dB")
        model.undo()
        XCTAssertEqual(drums.level, -3)
        model.undo()
        XCTAssertEqual(drums.level, 0)
        XCTAssertNil(model.undoLabel)

        // Songs can hold levels the slider does not reach.
        model.edit(.level(drums, centiDb: -4000))
        model.run(.quieter(drums.id))
        XCTAssertEqual(drums.level, -40)
        model.run(.louder(drums.id))
        XCTAssertEqual(drums.level, -24)
    }

    // MARK: Recording

    /// A new song at a quick tempo, with the first output, which the first input
    /// hears, going to headphones so that the click is on it.
    private func studio(_ name: String, _ engine: Engine? = nil) async throws -> AppModel {
        let model = try makeModel(engine)
        try await openSimulated(model)
        model.setUse(.output(.headphones), channel: 0)
        model.setUse(.input(.line), channel: 0)
        try await wait(model, "labelled") { model.hasHeadphones && model.inputKind(0) == .line && model.isReady }
        model.newSong(at: try songURL(name))
        try await wait(model, "a song") { model.song != nil }
        model.setTempo("240")
        return model
    }

    #if canImport(AVFAudio)
    /// The highest sample of the only recording in the song's folder.
    private func loudest(inTakeOf model: AppModel) throws -> Float {
        let all = FileManager.default.enumerator(at: folder, includingPropertiesForKeys: nil)?.allObjects as? [URL]
        let file = try AVAudioFile(forReading: XCTUnwrap(all?.first { $0.pathExtension == "wav" }))
        let sound = try XCTUnwrap(
            AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(file.length)))
        try file.read(into: sound)
        let samples = UnsafeBufferPointer(start: sound.floatChannelData?[0], count: Int(sound.frameLength))
        return samples.reduce(0) { max($0, abs($1)) }
    }
    #endif

    private func files(of model: AppModel) throws -> [String] {
        let pool = try XCTUnwrap(model.songURL).appendingPathComponent("Audio")
        return try FileManager.default.contentsOfDirectory(atPath: pool.path).sorted()
    }

    func testATakeIsCountedInRecordedAndPlayedBack() async throws {
        let model = try await studio("Take")
        model.selectedPart = model.parts[4].id
        XCTAssertEqual(model.takeName, "Bass 1")
        XCTAssertTrue(model.press(.record, typing: false))
        XCTAssertEqual(model.lens, .track)
        var counted: [Int] = []
        try await wait(model, "recording") {
            if case .countIn(let left) = model.recording, left > 0, counted.last != left { counted.append(left) }
            return model.recording == .on
        }
        XCTAssertEqual(counted, [4, 3, 2, 1])
        XCTAssertNil(model.message)

        // Nothing else may touch the song or the interface meanwhile.
        model.setTempo("90")
        XCTAssertEqual(model.message, "Stop recording first.")
        XCTAssertEqual(model.song?.tempo, "240")
        model.run(.mute(model.parts[0].id, true))
        XCTAssertEqual(model.message, "Stop recording first.")
        XCTAssertFalse(model.parts[0].muted)
        model.moveTone(.body, to: 3)
        XCTAssertNil(model.song?.parts[0].effects)
        model.undo()
        model.setUp()
        XCTAssertFalse(model.settingUp)
        model.goToStart()
        model.go(toBar: 20)
        XCTAssertEqual(model.viewStart, 0)
        model.openSong(at: try songURL("Other"))
        model.setRecordInputs([1])
        XCTAssertEqual(model.recordInputs, [0])
        // Looking around is fine, and does not move the take.
        model.selectedPart = model.parts[0].id
        model.go(to: .write)
        XCTAssertEqual(model.takeName, "Bass 1")
        XCTAssertEqual(model.recordingPart.name, "Bass")

        try await wait(model, "bar 2") { model.position.bar == 2 }
        XCTAssertTrue(model.press(.space, typing: false))
        try await wait(model, "in the song") { model.recording == .off }
        XCTAssertEqual(model.song?.takes.map(\.name), ["Bass 1"])
        XCTAssertTrue(model.hasRecordings(model.parts[4]))
        XCTAssertEqual(try files(of: model), ["Bass 1.wav"])
        XCTAssertEqual(model.undoLabel, "Recorded Bass 1")
        XCTAssertEqual(model.recordings.map(\.title), ["Bass 1"])
        XCTAssertEqual(model.recordings.first?.part, model.parts[4].id)
        try await wait(model, "its outline") { model.outlinesRead == 1 }
        XCTAssertNil(model.notice)
        try await wait(model, "back at its start") {
            !model.playing && model.position == SongPosition(bar: 1, beat: 1)
        }

        // It recorded the click, which now also comes from the other outputs.
        model.setRecordInputs([1])
        try await wait(model, "the other input") { model.isReady }
        model.playOrStop()
        try await wait(model, "played back") { model.position.bar == 1 && model.level.verdict == .good }
        model.playOrStop()

        model.undo()
        XCTAssertFalse(model.hasRecordings(model.parts[4]))
        XCTAssertEqual(model.recordings, [], "still on the timeline")
        XCTAssertEqual(try files(of: model), ["Bass 1.wav"], "undo deleted a recording")
        let read = model.outlinesRead
        model.redo()
        XCTAssertTrue(model.hasRecordings(model.parts[4]))
        XCTAssertEqual(model.recordings.map(\.title), ["Bass 1"])
        try await wait(model, "its outline again") { model.outlinesRead > read }
    }

    // MARK: Keeping what was played without recording

    /// The click is what is played: the first input hears it.
    func testWhatWasPlayedAlongWithTheSongIsKeptWhereItWasPlayed() async throws {
        let model = try await studio("Along")
        model.selectedPart = model.parts[4].id
        model.go(toBar: 3)
        try await wait(model, "bar 3") { model.position.bar == 3 }
        model.playOrStop()
        try await wait(model, "bar 5") { model.position.bar == 5 }
        model.keepWhatIPlayed()
        XCTAssertTrue(model.keeping)
        // The song stays as it is until it is in.
        model.setTempo("90")
        XCTAssertEqual(model.message, "Still keeping what you played. Try again in a moment.")
        model.recordOrStop()
        XCTAssertEqual(model.recording, .off)
        try await wait(model, "in the song") { !model.keeping }
        XCTAssertEqual(
            model.message, "Kept what you just played as Bass 1 at bar 3, where you played it. Undo takes it out.")
        XCTAssertTrue(model.playing, "keeping it stopped the song")
        XCTAssertEqual(model.song?.tempo, "240")
        XCTAssertEqual(model.song?.takes.map(\.name), ["Bass 1"])
        XCTAssertEqual(model.recordings.first?.part, model.parts[4].id)
        XCTAssertEqual(model.recordings.first?.from ?? 0, 2, accuracy: 0.001)
        XCTAssertEqual(try files(of: model), ["Bass 1.wav"])
        XCTAssertEqual(model.undoLabel, "Kept Bass 1")
        model.playOrStop()
        model.undo()
        XCTAssertEqual(model.recordings, [])
        XCTAssertEqual(try files(of: model), ["Bass 1.wav"], "undo deleted it")
        XCTAssertNil(model.notice)
    }

    func testNotesFromAKeyboardAreKeptWithoutAnySound() async throws {
        let engine = try XCTUnwrap(Engine(simulated: true, loopback: true))
        let model = try makeModel(engine)
        model.newSong(at: try songURL("Notes"))
        try await wait(model, "a song") { model.song != nil }
        try await openSimulated(model)
        let keys = try XCTUnwrap(model.parts.first { $0.name == "Keys / Organ" })
        XCTAssertNotEqual(model.selectedPart, keys.id)
        XCTAssertTrue(engine.simulateMIDI([0x90, 60, 100, 0x90, 67, 100]))
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertTrue(engine.simulateMIDI([0x80, 60, 0, 0x80, 67, 0]))
        try await Task.sleep(nanoseconds: 100_000_000)
        model.keepWhatIPlayed()
        try await wait(model, "in the song") { !model.keeping }
        XCTAssertEqual(
            model.message, "Kept the notes you just played on Keys / Organ at bar 1. Undo takes them out.")
        XCTAssertNil(model.notice)
        XCTAssertEqual(model.song?.takes, [])
        XCTAssertEqual(try files(of: model), [])
        XCTAssertEqual(model.song?.parts.first { $0.id == keys.id }?.instrument?.kind, "electric_piano")
        let block = try XCTUnwrap(model.playedNotes.first)
        XCTAssertEqual(block.part, keys.id)
        XCTAssertTrue(model.hasRecordings(keys), "notes are something recorded")
        XCTAssertFalse(model.hasRecordings(model.parts[0]))
        XCTAssertEqual(block.notes.map(\.key), [60, 67])
        XCTAssertGreaterThan(block.notes[0].to, block.notes[0].from)
        model.undo()
        XCTAssertEqual(model.playedNotes, [])
        XCTAssertFalse(model.hasRecordings(keys))
        // It has an instrument no more, but still the name.
        XCTAssertEqual(model.partForNotes, keys.id)
        XCTAssertNil(model.song?.parts.first { $0.id == keys.id }?.instrument)
    }

    /// The click is what is sung, and the keyboard is played with it.
    func testNotesPlayedAlongWithSoundGoOnTheirOwnPart() async throws {
        let engine = try XCTUnwrap(Engine(simulated: true, loopback: true))
        let model = try await studio("Both", engine)
        let keys = try XCTUnwrap(model.parts.first { $0.name == "Keys / Organ" })
        model.playOrStop()
        try await wait(model, "bar 2") { model.position.bar == 2 }
        XCTAssertTrue(engine.simulateMIDI([0x90, 60, 100]))
        try await wait(model, "bar 3") { model.position.bar == 3 }
        XCTAssertTrue(engine.simulateMIDI([0x80, 60, 0]))
        model.keepWhatIPlayed()
        try await wait(model, "in the song") { !model.keeping }
        XCTAssertEqual(
            model.message,
            "Kept what you just played as Vocals 1, and its notes on Keys / Organ, at bar 1, where you played it. Undo takes it out."
        )
        XCTAssertEqual(model.recordings.map { $0.part }, [model.parts[0].id])
        XCTAssertEqual(model.playedNotes.map { $0.part }, [keys.id])
        model.undo()
        XCTAssertEqual(model.recordings, [])
        XCTAssertEqual(model.playedNotes, [])
        // On the keyboard's own part the notes are enough, whatever the mic
        // heard of them, or its sound if that is what is wanted there.
        let kept = try files(of: model)
        model.selectedPart = keys.id
        model.keepWhatIPlayed()
        try await wait(model, "its notes in the song") { !model.keeping }
        XCTAssertEqual(model.recordings, [])
        XCTAssertEqual(model.playedNotes.map { $0.part }, [keys.id])
        XCTAssertEqual(try files(of: model), kept, "the sound was left behind")
        model.undo()
        model.setRecordsNotes(false)
        model.keepWhatIPlayed()
        try await wait(model, "in the song again") { !model.keeping }
        XCTAssertEqual(model.recordings.map { $0.part }, [keys.id])
        XCTAssertEqual(model.playedNotes, [])
    }

    // MARK: Recording notes

    /// A song at 240 bpm with its keys selected, and what plays them.
    private func keysStudio(_ name: String) async throws -> (model: AppModel, engine: Engine, part: BandPart) {
        let engine = try XCTUnwrap(Engine(simulated: true, loopback: true))
        let model = try await studio(name, engine)
        let keys = try XCTUnwrap(model.parts.first { $0.name == "Keys / Organ" })
        model.selectedPart = keys.id
        // No mic is asked for.
        model.mayRecord = { false }
        return (model, engine, keys)
    }

    /// Records a key from beat 2 to 3 of each of `bars`, and stops in the bar after.
    private func play(_ key: UInt8, inBars bars: ClosedRange<Int>, _ model: AppModel, _ engine: Engine) async throws {
        for bar in bars {
            try await wait(model, "bar \(bar)") {
                model.recording == .on && model.position.bar == bar && model.position.beat == 2
            }
            XCTAssertTrue(engine.simulateMIDI([0x90, key, 100]))
            try await wait(model, "beat 3") { model.position.beat == 3 }
            XCTAssertTrue(engine.simulateMIDI([0x80, key, 0]))
        }
        try await wait(model, "the bar after") { model.position.bar == bars.upperBound + 1 }
    }

    /// Bars with notes on the timeline, from 1, and their keys.
    private func notes(_ model: AppModel) -> [String] {
        model.playedNotes.flatMap { block in
            block.notes.map { (at: $0.from, key: $0.key) }
        }.sorted { $0.at < $1.at }.map { "\(Int($0.at) + 1): \($0.key)" }
    }

    func testRecordTakesTheNotesYouPlayOnAnInstrument() async throws {
        let (model, engine, keys) = try await keysStudio("Record notes")
        XCTAssertTrue(model.recordsNotes)
        XCTAssertEqual(model.takeName, "Notes on Keys / Organ")
        model.recordOrStop()
        XCTAssertNil(model.message)
        XCTAssertEqual(model.recording, .countIn(0))
        try await play(60, inBars: 1...3, model, engine)
        XCTAssertFalse(model.speakersMuted, "no mic hears them")
        model.recordOrStop()
        try await wait(model, "in the song") { model.recording == .off }
        XCTAssertEqual(
            model.message, "Your notes are on Keys / Organ. Play to hear them, or undo to take them out.")
        XCTAssertNil(model.notice)
        XCTAssertEqual(notes(model), ["1: 60", "2: 60", "3: 60"])
        XCTAssertEqual(model.song?.takes, [])
        XCTAssertEqual(try files(of: model), [])
        XCTAssertEqual(model.undoLabel, "Recorded notes on Keys / Organ")
        let first = model.song

        // Over the second bar only. It stops by itself.
        model.choose(bars: 2, to: 2)
        model.setRepeats(true)
        model.recordOrStop()
        XCTAssertEqual(
            model.message, "Notes are recorded once through: repeating is only for sound so far.")
        try await play(72, inBars: 1...2, model, engine)
        try await wait(model, "punched in") { model.recording == .off }
        XCTAssertEqual(notes(model), ["1: 60", "2: 72", "3: 60"])
        model.undo()
        XCTAssertEqual(model.song, first)
        model.forgetBars()

        // From the start again, but only as far as it is played.
        model.go(toBar: 1)
        try await wait(model, "bar 1") { model.position.bar == 1 }
        model.recordOrStop()
        try await play(64, inBars: 1...1, model, engine)
        model.recordOrStop()
        try await wait(model, "over it") { model.recording == .off }
        XCTAssertEqual(notes(model), ["1: 64", "2: 60", "3: 60"])

        // A pass without notes leaves all as it is.
        let before = model.song
        model.go(toBar: 1)
        model.recordOrStop()
        try await wait(model, "silence") { model.recording == .on && model.position.beat == 3 }
        model.recordOrStop()
        try await wait(model, "nothing") { model.recording == .off }
        XCTAssertEqual(model.message, "You played no notes, so the song has not changed.")
        XCTAssertEqual(model.song, before)

        // Or its sound, if that is chosen. Then the mic counts again.
        model.setRecordsNotes(false)
        XCTAssertEqual(model.takeName, "Keys / Organ 1")
        model.recordOrStop()
        XCTAssertEqual(model.recording, .off)
        XCTAssertTrue(model.message?.contains("System Settings") == true, model.message ?? "nothing said")
        model.selectedPart = model.parts[0].id
        XCTAssertFalse(model.recordsNotes)
        model.setRecordsNotes(true)
        XCTAssertFalse(model.recordsNotes, "vocals have no instrument")
        XCTAssertNotEqual(keys.id, model.part.id)
    }

    func testNotesAreTriedAgain() async throws {
        let (model, engine, _) = try await keysStudio("Again notes")
        XCTAssertFalse(model.canRetake)
        model.recordOrStop()
        try await play(60, inBars: 1...1, model, engine)
        // While it is on its way: that pass is taken out, and can be had back.
        model.retake()
        try await wait(model, "counting in again") { if case .countIn = model.recording { true } else { false } }
        XCTAssertEqual(model.message, "Your last notes are taken out. Undo brings them back.")
        XCTAssertEqual(notes(model), [])
        try await play(62, inBars: 1...1, model, engine)
        model.recordOrStop()
        try await wait(model, "in the song") { model.recording == .off }
        XCTAssertEqual(notes(model), ["1: 62"])
        XCTAssertTrue(model.canRetake)

        // Without a note the one before it is not touched any more.
        model.retake()
        try await wait(model, "recording") { model.recording == .on }
        XCTAssertEqual(notes(model), [])
        model.retake()
        try await wait(model, "once more") { if case .countIn = model.recording { true } else { false } }
        model.recordOrStop()
        try await wait(model, "called off") { model.recording == .off }
        XCTAssertEqual(model.message, "Count-in cancelled. Nothing was recorded.")
        XCTAssertEqual(model.undoLabel, "Took out the last notes of Keys / Organ")
        model.undo()
        XCTAssertEqual(notes(model), ["1: 62"])
        model.undo()
        model.undo()
        XCTAssertEqual(notes(model), ["1: 60"])
    }

    func testNotesPlayedBeforeTheInterfaceStoppedAreKept() async throws {
        let (model, engine, _) = try await keysStudio("Stopped notes")
        model.recordOrStop()
        try await play(60, inBars: 1...1, model, engine)
        engine.close()
        try await wait(model, "in the song") { model.recording == .off }
        XCTAssertEqual(notes(model), ["1: 60"])
        model.use(try XCTUnwrap(model.device))
        try await wait(model, "connected") { model.isReady }
        XCTAssertEqual(model.notice?.title, "Your notes end early, because the interface stopped.")
    }

    func testWhyNothingWasKept() async throws {
        let model = try makeModel()
        model.keepWhatIPlayed()
        XCTAssertEqual(model.message, "Open a song first, so that what you played has somewhere to go.")
        model.newSong(at: try songURL("None"))
        try await wait(model, "a song") { model.song != nil }
        model.keepWhatIPlayed()
        try await wait(model, "not connected") { !model.keeping }
        XCTAssertEqual(model.message, "Nothing to keep: Tonewood isn't connected to your audio interface.")
        try await openSimulated(model)
        model.keepWhatIPlayed()
        try await wait(model, "silence") { !model.keeping }
        XCTAssertEqual(model.message, "Nothing to keep: Input 1 was silent for the last two minutes, and no notes were played.")
        model.mayRecord = { false }
        model.keepWhatIPlayed()
        XCTAssertFalse(model.keeping)
        XCTAssertTrue(model.message?.contains("System Settings") ?? false, model.message ?? "none")
        XCTAssertEqual(try files(of: model), [])
        XCTAssertEqual(model.song?.takes, [])
    }

    func testQuittingWaitsForWhatIsBeingKept() async throws {
        let model = try await studio("Quit")
        model.playOrStop()
        try await wait(model, "bar 2") { model.position.bar == 2 }
        model.keepWhatIPlayed()
        var quit: String?? = nil
        model.finish { quit = $0 }
        XCTAssertTrue(quit == nil, "it did not wait")
        try await wait(model, "saved") { quit != nil }
        XCTAssertEqual(quit, .some(nil))
        XCTAssertEqual(model.song?.takes.map(\.name), ["Vocals 1"])
    }

    func testACountInCanBeCancelled() async throws {
        let model = try await studio("Cancel")
        for early in [true, false] {
            model.recordOrStop()
            if !early { try await wait(model, "counting") { model.recording == .countIn(3) } }
            model.recordOrStop()
            try await wait(model, "cancelled") { model.recording == .off }
            XCTAssertEqual(model.message, "Count-in cancelled. Nothing was recorded.")
            XCTAssertEqual(try files(of: model), [])
            XCTAssertEqual(model.song?.takes, [])
            try await wait(model, "stopped") { !model.playing }
        }
    }

    /// The names of the takes that are on the timeline.
    private func placed(_ model: AppModel) -> [String] {
        let used = Set(model.song?.clips.map(\.take) ?? [])
        return model.song?.takes.filter { used.contains($0.id) }.map(\.name) ?? []
    }

    func testARetakeWhileRecordingSetsTheTakeAsideAndStartsFromTheSameBar() async throws {
        let model = try await studio("Again")
        XCTAssertFalse(model.canRetake)
        model.go(toBar: 3)
        model.recordOrStop()
        try await wait(model, "bar 4") { model.recording == .on && model.position.bar == 4 }
        XCTAssertTrue(model.canRetake)
        // The part it is on counts, not the one selected meanwhile.
        model.selectedPart = model.parts[4].id
        XCTAssertTrue(model.press(.retake, typing: false))
        // A second press changes nothing.
        XCTAssertTrue(model.press(.retake, typing: false))
        try await wait(model, "the next count-in") {
            if case .countIn = model.recording { model.takeName == "Vocals 2" } else { false }
        }
        XCTAssertEqual(model.message, "Vocals 1 is set aside, not deleted.")
        XCTAssertEqual(model.song?.takes.map(\.name), ["Vocals 1"])
        XCTAssertEqual(placed(model), [])
        try await wait(model, "recording again") { model.recording == .on }
        XCTAssertEqual(model.position.bar, 3)
        XCTAssertEqual(model.recordingPart.name, "Vocals")
        try await wait(model, "a beat on") { model.position.beat == 3 }
        model.recordOrStop()
        try await wait(model, "in the song") { model.recording == .off }
        XCTAssertEqual(model.song?.takes.map(\.name), ["Vocals 1", "Vocals 2"])
        XCTAssertEqual(placed(model), ["Vocals 2"])
        XCTAssertEqual(try files(of: model), ["Vocals 1.wav", "Vocals 2.wav"])
        XCTAssertNil(model.notice)

        // Undo goes back to the first take a step at a time.
        XCTAssertEqual(model.undoLabel, "Recorded Vocals 2")
        model.undo()
        XCTAssertEqual(model.undoLabel, "Set aside Vocals 1")
        model.undo()
        XCTAssertEqual(placed(model), ["Vocals 1"])
        XCTAssertEqual(try files(of: model), ["Vocals 1.wav", "Vocals 2.wav"])
    }

    func testARetakeAfterATakeGoesBackToWhereItStarted() async throws {
        let model = try await studio("After")
        model.go(toBar: 2)
        model.recordOrStop()
        try await wait(model, "recording") { model.recording == .on && model.position.beat == 3 }
        model.recordOrStop()
        try await wait(model, "in the song") { model.recording == .off }
        XCTAssertTrue(model.canRetake)
        model.go(toBar: 9)
        try await wait(model, "bar 9") { model.position.bar == 9 }

        // Nothing is set aside for a take that can't start.
        model.mayRecord = { false }
        model.retake()
        XCTAssertEqual(model.recording, .off)
        XCTAssertEqual(placed(model), ["Vocals 1"])
        model.mayRecord = { true }

        model.retake()
        XCTAssertEqual(placed(model), [])
        // Again during the count-in: only the count starts over.
        try await wait(model, "counting") { model.recording == .countIn(3) }
        model.retake()
        try await wait(model, "counting from the top") { model.recording == .countIn(4) }
        try await wait(model, "recording") { model.recording == .on }
        XCTAssertEqual(model.position.bar, 2)
        XCTAssertEqual(model.takeName, "Vocals 2")
        XCTAssertEqual(model.song?.takes.map(\.name), ["Vocals 1"])
        try await wait(model, "a beat on") { model.position.beat == 3 }

        // Quitting comes before trying again.
        model.retake()
        var quit: String?? = nil
        model.finish { quit = $0 }
        try await wait(model, "saved") { quit != nil }
        XCTAssertEqual(quit, .some(nil))
        XCTAssertEqual(model.recording, .off)
        XCTAssertEqual(placed(model), ["Vocals 2"])
    }

    func testARetakeLeavesOtherTakesAlone() async throws {
        let model = try await studio("Others")
        model.recordOrStop()
        try await wait(model, "recording") { model.recording == .on && model.position.beat == 3 }
        model.recordOrStop()
        try await wait(model, "in the song") { model.recording == .off }

        // Another part has no take to set aside, so this only records.
        model.selectedPart = model.parts[4].id
        XCTAssertFalse(model.canRetake)
        model.retake()
        try await wait(model, "counting") { model.recording == .countIn(3) }
        XCTAssertEqual(model.takeName, "Bass 1")
        // Nor does starting that count-in over touch the first part's take.
        model.retake()
        try await wait(model, "counting from the top") { model.recording == .countIn(4) }
        XCTAssertEqual(placed(model), ["Vocals 1"])
        model.recordOrStop()
        try await wait(model, "cancelled") { model.recording == .off }

        // One that was undone is not there to set aside.
        model.selectedPart = model.parts[0].id
        XCTAssertTrue(model.canRetake)
        model.undo()
        XCTAssertFalse(model.canRetake)
    }

    // MARK: Only some bars, and choosing between takes

    /// Where each take is heard, in bars from 0, rounded to beats of 4/4.
    private func heard(_ model: AppModel) -> [String: [ClosedRange<Double>]] {
        let round = { (bar: Double) in (bar * 4).rounded() / 4 }
        return Dictionary(
            uniqueKeysWithValues: model.takes.map { lane in
                (lane.name, lane.heard.map { round($0.lowerBound)...round($0.upperBound) })
            })
    }

    func testOnlyTheChosenBarsAreReplaced() async throws {
        let model = try await studio("Punch")
        model.recordOrStop()
        try await wait(model, "bar 7") { model.recording == .on && model.position.bar == 7 }
        model.recordOrStop()
        try await wait(model, "the first take") { model.recording == .off }
        XCTAssertEqual(model.takes.map(\.name), ["Vocals 1"])
        let whole = try XCTUnwrap(heard(model)["Vocals 1"])
        let before = model.song

        model.setRunUp(1)
        model.choose(bars: 4, to: 3)
        XCTAssertEqual(model.stretch, 3...4)
        model.recordOrStop()
        var phases: [AppModel.Punch] = []
        var bars: [Int] = []
        try await wait(model, "it stops by itself") {
            if model.recording == .on, let phase = model.punching {
                if phases.last != phase { phases.append(phase) }
                if bars.last != model.position.bar { bars.append(model.position.bar) }
                XCTAssertEqual(model.isLive, phase == .inside)
                XCTAssertEqual(model.isLive, (3...4).contains(model.position.bar))
            }
            return model.recording == .off
        }
        XCTAssertEqual(phases, [.before, .inside, .after])
        XCTAssertEqual(bars.prefix(4), [2, 3, 4, 5])
        XCTAssertNil(model.punching)
        XCTAssertNil(model.notice)
        XCTAssertEqual(model.message, "Vocals 2 is in bars 3 to 4. Play to hear it, or undo to take it out.")
        XCTAssertEqual(model.takes.map(\.name), ["Vocals 2", "Vocals 1"])
        XCTAssertEqual(heard(model)["Vocals 2"], [2...4])
        XCTAssertEqual(heard(model)["Vocals 1"], [0...2, 4...whole[0].upperBound])

        // Again: the new one takes its place, and nothing is left silent.
        XCTAssertTrue(model.canRetake)
        model.retake()
        try await wait(model, "once more") { model.recording == .off && model.takes.count == 3 }
        XCTAssertEqual(heard(model)["Vocals 3"], [2...4])
        XCTAssertEqual(heard(model)["Vocals 2"], [])
        model.undo()
        model.undo()
        XCTAssertEqual(model.song, before)
        XCTAssertTrue(model.press(.escape, typing: false))
        XCTAssertNil(model.stretch)
        XCTAssertFalse(model.press(.escape, typing: false))
    }

    func testBarsAreRepeatedAndEveryPassIsATake() async throws {
        let model = try await studio("Loop")
        model.run(.repeatBars)
        XCTAssertFalse(model.repeats)
        XCTAssertTrue(model.message?.hasPrefix("Choose some bars") ?? false)
        model.setRunUp(1)
        model.choose(bars: 3, to: 4)
        model.run(.repeatBars)
        XCTAssertTrue(model.repeats)
        let before = model.song
        model.recordOrStop()
        var bars: [Int] = []
        try await wait(model, "well into the third pass") {
            guard model.recording == .on else { return false }
            if bars.last != model.position.bar { bars.append(model.position.bar) }
            XCTAssertEqual(model.isLive, model.position.bar >= 3)
            XCTAssertEqual(model.pass != nil, model.isLive)
            return model.pass == 3 && model.position == SongPosition(bar: 4, beat: 3)
        }
        XCTAssertEqual(bars, [2, 3, 4, 3, 4, 3, 4])
        XCTAssertEqual(model.liveTitle, "● Recording, pass 3")
        model.recordOrStop()
        try await wait(model, "stopped") {
            XCTAssertLessThan(model.position.bar, 5, "it stays in the bars")
            return model.recording == .off
        }
        XCTAssertNil(model.pass)
        XCTAssertNil(model.notice)
        XCTAssertEqual(
            model.message,
            "3 passes of bars 3 to 4 are takes now. You hear Vocals 1, pass 2. Choose another in Sculpt.")
        XCTAssertEqual(model.takes.map(\.name), ["Vocals 1, pass 3", "Vocals 1, pass 2", "Vocals 1"])
        XCTAssertEqual(model.takeCount, "3 takes")
        XCTAssertEqual(heard(model)["Vocals 1, pass 2"], [2...4])
        XCTAssertEqual(heard(model)["Vocals 1"], [])
        // They lie over each other, and one outline is read for all.
        try await wait(model, "outlines") {
            model.takes.allSatisfy { lane in
                model.outline(of: lane, on: Timeline(width: 1200, height: 40)).filter { $0.frame.z == 1 }.count > 100
            }
        }
        model.choose(take: model.takes[2].id)
        XCTAssertEqual(heard(model)["Vocals 1"], [2...4])
        XCTAssertEqual(heard(model)["Vocals 1, pass 2"], [])
        model.undo()

        // Again, stopped in the first pass: one take, over what was played.
        XCTAssertTrue(model.canRetake)
        model.retake()
        try await wait(model, "once more") { model.pass == 1 && model.position.bar == 4 }
        model.recordOrStop()
        try await wait(model, "in the song") { model.recording == .off }
        XCTAssertEqual(model.takes.count, 4)
        XCTAssertEqual(model.takes.first?.name, "Vocals 2")
        model.undo()
        model.undo()
        XCTAssertEqual(model.song, before)

        // Playing goes on past the bars again.
        model.playOrStop()
        try await wait(model, "past them") { model.position.bar == 5 }
        model.playOrStop()
    }

    func testAKeyboardsButtonsWorkAndItsKnobsAreTaught() async throws {
        let engine = try XCTUnwrap(Engine(simulated: true, loopback: true))
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        let model = AppModel(engine: engine, settings: settings, labelFile: labelFile)
        try await openSimulated(model)
        model.newSong(at: try songURL("Keyboard"))
        try await wait(model, "a song") { model.song != nil }
        let move = { (channel: UInt8, number: UInt8, value: UInt8) in
            XCTAssertTrue(engine.simulateMIDI([0xB0 + channel - 1, number, value]))
        }
        let press = { (number: UInt8) in
            move(16, number, 127)
            move(16, number, 0)
        }
        // An Oxygen 25's buttons, without being taught.
        press(117)
        try await wait(model, "playing") { model.playing && model.position.beat > 1 }
        press(117)
        press(116)
        try await wait(model, "stopped") { !model.playing }
        XCTAssertNotEqual(model.position, SongPosition(bar: 1, beat: 1))
        press(116)
        try await wait(model, "at the start") { model.position == SongPosition(bar: 1, beat: 1) }
        press(118)
        try await wait(model, "recording") { model.recording == .on && model.position.beat > 1 }
        press(114)
        try await wait(model, "again") { model.recording == .countIn(4) && model.song?.takes.count == 1 }
        press(116)
        try await wait(model, "called off") { model.recording == .off }

        // A knob, which does not jump.
        let level = { model.part.level }
        move(1, 71, 10)
        model.learn(.level)
        try await wait(model, "taught") { model.learning == nil }
        XCTAssertEqual(model.controls.target(of: ControlID(keyboard: "Oxygen 25 (simulated)", channel: 1, number: 71)), .level)
        XCTAssertEqual(level(), 0)
        move(1, 71, 12)
        try await wait(model, "told") { model.message?.contains("Turn the knob up") ?? false }
        XCTAssertEqual(level(), 0)
        for value in stride(from: UInt8(20), through: 120, by: 10) { move(1, 71, value) }
        try await wait(model, "turned up") { level() > 4 && level() < 5 }
        move(1, 71, 0)
        try await wait(model, "all the way down") { level() == BandPart.levels.lowerBound }
        model.undo()
        XCTAssertEqual(level(), 0, "one step")
        // It has to take hold again.
        move(1, 71, 3)
        try await wait(model, "told again") { model.message?.contains("Turn the knob up") ?? false }
        XCTAssertEqual(level(), 0)

        // While setting up they only say what they are.
        model.settingUp = true
        press(117)
        try await wait(model, "named") { model.message == "That one is: play." }
        XCTAssertFalse(model.playing)
        // It is remembered, until it is forgotten.
        XCTAssertEqual(AppModel(engine: nil, settings: settings, labelFile: labelFile).controls, model.controls)
        model.forgetControl(.level)
        XCTAssertEqual(AppModel(engine: nil, settings: settings, labelFile: labelFile).controls, ControlMap())
    }

    func testAKeyboardPlaysTheSelectedPart() async throws {
        let engine = try XCTUnwrap(Engine(simulated: true, loopback: true))
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        let model = AppModel(engine: engine, settings: settings, labelFile: labelFile)
        try await openSimulated(model)
        // The input hears it from there.
        model.setUse(.output(.headphones), channel: 0)
        try await wait(model, "reopened") { model.hasHeadphones && model.isReady }
        model.newSong(at: try songURL("Played"))
        try await wait(model, "a song") { model.song != nil }
        func play(_ key: UInt8, _ sounds: Bool, _ what: String) async throws {
            // Until the engine has the part, a key plays the one before it.
            try await wait(model, "quiet before \(what)") { engine.hasAnswered && model.level.lit == 0 }
            XCTAssertTrue(engine.simulateMIDI([0x90, key, 100]))
            if sounds {
                try await wait(model, what) { model.level.lit > 0 }
            } else {
                for _ in 0..<60 {
                    model.tick()
                    XCTAssertEqual(model.level.lit, 0, what)
                    try await Task.sleep(nanoseconds: 5_000_000)
                }
            }
            XCTAssertTrue(engine.simulateMIDI([0x80, key, 0]))
        }
        XCTAssertEqual(model.part.name, "Vocals")
        try await play(60, false, "vocals have no instrument")
        model.selectedPart = try XCTUnwrap(model.parts.first { $0.name == "Keys / Organ" }).id
        try await play(60, true, "an electric piano")
        XCTAssertNil(model.message)
        // A key held down is let go with the part.
        XCTAssertTrue(engine.simulateMIDI([0x90, 64, 100]))
        try await wait(model, "held") { model.level.lit > 0 }
        model.selectedPart = model.parts[0].id
        try await play(62, false, "vocals again")
    }

    func testTheMacsOwnKeyboardPlays() async throws {
        let model = try makeModel()
        model.toggleTypedKeys()
        XCTAssertNil(model.typedKeys, "there is nothing to play")
        XCTAssertNotNil(model.message)
        model.newSong(at: try songURL("Typed"))
        try await wait(model, "a song") { model.song != nil }
        let a: UInt16 = 0, r: UInt16 = 15, tab: UInt16 = 48
        XCTAssertFalse(model.pressTypedKey(a, typing: false), "not asked to yet")
        model.run(.typedKeys)
        XCTAssertEqual(model.part.name, "Keys / Organ")
        XCTAssertEqual(model.typedKeysProblem?.text, "Not connected to anything that sounds")
        try await openSimulated(model)
        // The input hears it from there.
        model.setUse(.output(.headphones), channel: 0)
        try await wait(model, "reopened") { model.hasHeadphones && model.isReady }
        XCTAssertNil(model.typedKeysProblem)

        XCTAssertFalse(model.pressTypedKey(a, typing: true), "a text field has the letters")
        XCTAssertFalse(model.pressTypedKey(r, typing: false), "R still records")
        XCTAssertTrue(model.pressTypedKey(a, typing: false))
        XCTAssertTrue(model.pressTypedKey(a, typing: false, repeated: true))
        try await wait(model, "heard") { model.level.lit > 0 }
        XCTAssertEqual(TypedKeys.keys.filter { model.typedKeys?.isDown($0) == true }.map(\.label), ["A"])
        model.releaseTypedKey(a)
        try await wait(model, "let go") { model.level.lit == 0 }
        // The pedal goes with the keys when the window is left.
        XCTAssertTrue(model.pressTypedKey(tab, typing: false))
        XCTAssertTrue(model.pressTypedKey(a, typing: false))
        model.releaseTypedKey(a)
        try await wait(model, "sustained") { model.level.lit > 0 }
        XCTAssertEqual(model.typedKeys?.sustains, true)
        model.letGoOfTypedKeys()
        try await wait(model, "all let go") { model.level.lit == 0 }

        model.selectedPart = model.parts[0].id
        XCTAssertEqual(model.typedKeysProblem?.text, "Vocals has no instrument")
        model.playInstrument()
        XCTAssertNil(model.typedKeysProblem)
        XCTAssertTrue(model.press(.escape, typing: false))
        XCTAssertNil(model.typedKeys)
        XCTAssertFalse(model.pressTypedKey(a, typing: false))
    }

    func testTypedNotesAreKept() async throws {
        // Its input does not hear them, or their sound would be kept instead.
        let model = try makeModel(Engine(simulated: true))
        model.newSong(at: try songURL("Kept"))
        try await wait(model, "a song") { model.song != nil }
        try await openSimulated(model)
        model.toggleTypedKeys()
        // C, and with it the G above.
        for code: UInt16 in [0, 5] { XCTAssertTrue(model.pressTypedKey(code, typing: false)) }
        try await Task.sleep(nanoseconds: 300_000_000)
        for code: UInt16 in [0, 5] { model.releaseTypedKey(code) }
        try await Task.sleep(nanoseconds: 100_000_000)
        model.run(.keepPlayed)
        try await wait(model, "in the song") { !model.keeping }
        XCTAssertEqual(model.playedNotes.first?.notes.map(\.key), [60, 67])
    }

    func testASectionHasItsOwnTempoTimeAndEnding() async throws {
        let model = try makeModel()
        model.newSong(at: try songURL("Feel"))
        try await wait(model, "a song") { model.song != nil }
        model.add(.verse)
        model.add(.outro)
        var verse: SongSection { model.sections[0] }
        var outro: SongSection { model.sections[1] }
        func points(_ index: Int) -> [[Int?]] {
            (model.song?.sections[index].tempo ?? []).map { [$0.tick, $0.milliBpm, $0.bend] }
        }
        XCTAssertEqual(model.details(of: verse), "")
        model.setTempo(faster: 4, of: verse)
        XCTAssertEqual(points(0), [[0, 124_000, nil]])
        XCTAssertEqual(model.details(of: verse), "124 bpm")
        model.setSlowing(2, of: outro)
        XCTAssertEqual(points(1), [[0, 120_000, nil], [7_680, 120_000, 0], [15_360, 90_000, nil]])
        XCTAssertEqual(model.slowing(of: outro), 2)
        XCTAssertFalse(model.hasOwnTempo(outro))
        XCTAssertEqual(model.undoLabel, "Outro ending changed")

        // They go along with the song's, in one step.
        model.setTempo("100")
        XCTAssertEqual(points(0), [[0, 104_000, nil]])
        XCTAssertEqual(points(1), [[0, 100_000, nil], [7_680, 100_000, 0], [15_360, 75_000, nil]])
        model.undo()
        XCTAssertEqual(points(0), [[0, 124_000, nil]])
        XCTAssertEqual(model.song?.tempo, "120")

        // Seven bars and a short one; the next section is one bar line on.
        model.setLastBar(.init(beats: 2, unit: 4), of: verse)
        XCTAssertEqual(model.song?.sections[0].lengthTicks, 7 * 3_840 + 1_920)
        XCTAssertEqual([verse.bars, outro.firstBar], [8, 9])
        XCTAssertEqual(model.details(of: verse), "last bar 2/4, 124 bpm")
        model.setSlowing(4, of: verse)
        XCTAssertEqual(points(0).map { $0[0] }, [0, 4 * 3_840, 7 * 3_840 + 1_920])
        // Longer or shorter, the end stays the end.
        model.setBars(3, of: verse)
        XCTAssertEqual(model.song?.sections[0].lengthTicks, 2 * 3_840 + 1_920)
        XCTAssertEqual(model.slowing(of: verse), 3)
        XCTAssertEqual(points(0).map { $0[0] }, [0, 2 * 3_840 + 1_920])
        XCTAssertEqual([verse.bars, outro.firstBar], [3, 4])
        model.setBars(1, of: verse)
        XCTAssertNil(model.lastBar(of: verse))
        XCTAssertEqual(verse.bars, 1)
        model.setLastBar(.init(beats: 3, unit: 4), of: verse)
        XCTAssertEqual(model.message, "Verse 1 is only one bar. Change its time instead.")

        model.setTime(.init(beats: 6, unit: 8), of: outro)
        XCTAssertEqual(model.song?.sections[1].lengthTicks, 4 * 2_880)
        XCTAssertEqual(outro.bars, 4)
        XCTAssertEqual(model.slowing(of: outro), 2)
        model.setTime(nil, of: outro)
        XCTAssertNil(model.time(of: outro))
        model.setTempo("fast", of: outro)
        XCTAssertEqual(model.message, "A tempo is a number from 20 to 400.")
        model.setTempo("92,5", of: outro)
        XCTAssertEqual(model.tempo(of: outro), "92.5")
        model.setTempo(nil, of: outro)
        model.run(.slow(outro.id))
        XCTAssertEqual(points(1), [])
        model.run(.slow(outro.id))
        XCTAssertEqual(points(1).count, 3)
    }

    func testSectionsAreMovedWithTheirRecordingsAndWords() async throws {
        let model = try makeModel()
        try await openSimulated(model)
        model.add(.verse)
        XCTAssertEqual(model.message, "Open a song first.")
        model.newSong(at: try songURL("Sections"))
        try await wait(model, "a song") { model.song != nil }
        model.setTempo("240")
        // Recorded first, and only then divided.
        model.recordOrStop()
        try await wait(model, "bar 4") { model.recording == .on && model.position.bar >= 4 }
        model.recordOrStop()
        try await wait(model, "recorded") { model.recording == .off && model.recordings.count == 1 }
        model.add(.turnaround)
        model.add(.chorus)
        XCTAssertEqual(model.sections.map(\.name), ["Turnaround", "Chorus 1"])
        XCTAssertEqual(model.sections.map(\.firstBar), [1, 3])
        XCTAssertEqual(model.recordings[0].clips.count, 1, "nothing is cut yet")

        model.setCapo(2)
        XCTAssertTrue(model.setWords("[G]We left the [D]light", of: model.sections[1]))
        XCTAssertEqual(model.sections[1].phrases[0].cells.map(\.at), [2, 4])
        XCTAssertEqual(model.prompt?.now.first?.chord, "G")
        XCTAssertFalse(model.setWords("[X]We", of: model.sections[1]))
        XCTAssertTrue(model.message?.contains("chords start with a letter") ?? false, model.message ?? "none")
        model.setCapo(0)
        XCTAssertEqual(model.sections[1].words, "[A]We left the [E]light")

        model.choose(bars: 1, to: 2)
        model.addArrangement()
        XCTAssertEqual(model.arrangement?.name, "B")
        model.move(model.sections[1].id, to: model.sections[0].id)
        XCTAssertEqual(model.sections.map(\.name), ["Chorus 1", "Turnaround"])
        XCTAssertNil(model.stretch, "other bars are there now")
        XCTAssertEqual(model.sections[0].phrases[0].cells.map(\.at), [0, 2])
        XCTAssertEqual(model.song?.clips.count, 2)
        XCTAssertEqual(model.takes.count, 1)
        XCTAssertEqual(model.takes[0].blocks.count, 2)
        XCTAssertEqual(Set(model.takes[0].blocks.map(\.id)).count, 2)
        XCTAssertEqual(model.takes[0].heard.last?.lowerBound ?? 0, 8, accuracy: 0.02)

        // The other arrangement is as it was.
        model.useNextArrangement()
        XCTAssertEqual(model.arrangement?.name, "A")
        XCTAssertEqual(model.sections.map(\.name), ["Turnaround", "Chorus 1"])
        model.duplicate(model.sections[0])
        XCTAssertEqual(model.sections.map(\.firstBar), [1, 3, 5])
        model.rename(model.sections[1], to: " Again ")
        XCTAssertEqual(model.sections[1].name, "Again")
        model.setBars(1, of: model.sections[1])
        XCTAssertEqual(model.sections.map(\.firstBar), [1, 3, 4])
        model.delete(model.sections[1])
        XCTAssertEqual(model.sections.map(\.name), ["Turnaround", "Chorus 1"])
        XCTAssertEqual(model.undoLabel, "Deleted Again")
        model.deleteArrangement()
        XCTAssertEqual(model.arrangements.map(\.name), ["B"])
        model.deleteArrangement()
        XCTAssertEqual(model.message, "There is only one arrangement.")
        while model.undoLabel != nil { model.undo() }
        XCTAssertEqual(model.sections, [])
        XCTAssertNil(model.prompt)
    }

    func testStoppingBeforeTheChosenBarsChangesNothing() async throws {
        let model = try await studio("Early")
        model.choose(bars: 4, to: 5)
        let before = model.song
        model.recordOrStop()
        try await wait(model, "the run-up") { model.punching == .before && model.recording == .on }
        XCTAssertEqual(model.position.bar, 2)
        model.recordOrStop()
        try await wait(model, "stopped") { model.recording == .off }
        XCTAssertEqual(model.message, "Stopped before bars 4 to 5, so the song has not changed.")
        XCTAssertNil(model.notice)
        XCTAssertEqual(model.song, before)

        // With no bar before them, one is counted in.
        model.choose(bars: 1, to: 1)
        model.recordOrStop()
        try await wait(model, "counted in") { model.recording == .countIn(4) }
        model.recordOrStop()
        try await wait(model, "called off") { model.recording == .off }
        XCTAssertNil(model.punching)
    }

    func testATakeIsChosenByDraggingAcrossIt() async throws {
        let model = try await studio("Comp")
        for last in [5, 5] {
            model.goToStart()
            try await wait(model, "at the start") { model.position == SongPosition(bar: 1, beat: 1) }
            model.recordOrStop()
            try await wait(model, "recorded") { model.recording == .on && model.position.bar == last }
            model.recordOrStop()
            try await wait(model, "in the song") { model.recording == .off }
        }
        let (second, first) = (model.takes[0], model.takes[1])
        // One alone, then the other from the second beat of bar 2 to bar 4.
        model.choose(take: first.id)
        XCTAssertEqual(model.undoLabel, "Chose Vocals 1")
        XCTAssertEqual(heard(model)["Vocals 1"]?.count, 1)
        model.choose(take: second.id, from: 2.97, to: 1.3)
        XCTAssertEqual(heard(model)["Vocals 2"]?.first, 1.25...3)
        XCTAssertEqual(heard(model)["Vocals 1"]?.first, 0...1.25)
        let before = model.song
        model.choose(take: second.id, from: 1.3, to: 1.31)
        XCTAssertEqual(model.song, before, "too short to mean anything")
        // The chosen bars, for those who don't drag.
        model.choose(bars: 1, to: 1)
        model.choose(take: second.id)
        XCTAssertEqual(heard(model)["Vocals 2"]?.first, 0...1)
        // Both are drawn, whether they are heard or not.
        try await wait(model, "outlines") { model.outlinesRead >= 2 }
        let timeline = Timeline(width: 1200, height: 40)
        for lane in model.takes {
            XCTAssertGreaterThan(model.outline(of: lane, on: timeline).filter { $0.frame.z == 1 }.count, 200)
        }
        // Another part has none.
        model.selectedPart = model.parts[1].id
        XCTAssertEqual(model.takes, [])
    }

    func testWhyATakeCannotStart() async throws {
        let model = try makeModel()
        model.recordOrStop()
        XCTAssertEqual(model.message, "Open a song first, so that the take has somewhere to go.")
        let url = try await recordedSong("Slow", rates: [44_100, 48_000])
        model.openSong(at: url)
        try await wait(model, "opened") { model.song != nil }
        model.recordOrStop()
        XCTAssertEqual(model.message, "Can't record: Tonewood isn't connected to your audio interface.")
        try await openSimulated(model)
        model.recordOrStop()
        XCTAssertTrue(model.message?.contains("44.1 kHz") ?? false, model.message ?? "none")
        model.newSong(at: try songURL("New"))
        try await wait(model, "a new song") { model.song?.title == "New" }
        model.mayRecord = { false }
        model.recordOrStop()
        XCTAssertTrue(model.message?.contains("System Settings") ?? false, model.message ?? "none")
        model.mayRecord = { true }
        XCTAssertEqual(model.recording, .off)
        // Its folder is gone, as if the disk had been taken out.
        let pool = try XCTUnwrap(model.songURL).appendingPathComponent("Audio")
        try FileManager.default.removeItem(at: pool)
        model.recordOrStop()
        try await wait(model, "refused") { model.recording == .off }
        XCTAssertTrue(model.message?.hasPrefix("Can't record") ?? false, model.message ?? "none")
    }

    /// As when the interface is unplugged: nobody asked the take to end.
    func testATakeCutShortIsKept() async throws {
        let engine = try XCTUnwrap(Engine(simulated: true, loopback: true))
        let model = AppModel(
            engine: engine, settings: try XCTUnwrap(UserDefaults(suiteName: suite)), labelFile: labelFile)
        try await openSimulated(model)
        model.newSong(at: try songURL("Cut"))
        try await wait(model, "a song") { model.song != nil }
        model.setTempo("240")
        model.recordOrStop()
        try await wait(model, "recording") { model.recording == .on && model.position.beat == 3 }
        engine.close()
        try await wait(model, "kept") { model.recording == .off }
        XCTAssertEqual(model.song?.takes.map(\.name), ["Vocals 1"])
        // First that nothing is connected, then what became of the take.
        XCTAssertEqual(model.notice?.fix, .setUp)
        model.use(try XCTUnwrap(model.device))
        try await wait(model, "connected") { model.isReady }
        XCTAssertEqual(model.notice?.title, "Vocals 1 ended early, because the interface stopped.")
        model.fix(.dismiss)
        XCTAssertNil(model.notice)
    }

    func testAFullDiskEndsTheTakeAndKeepsWhatFit() async throws {
        let model = try await studio("Full")
        // No file may grow past a third of a second of the take, which is told
        // in place of a signal that would end the tests.
        signal(SIGXFSZ, SIG_IGN)
        var limit = rlimit()
        XCTAssertEqual(getrlimit(fileSize, &limit), 0)
        let usual = limit
        defer {
            var usual = usual
            _ = setrlimit(fileSize, &usual)
        }
        limit.rlim_cur = 64 << 10
        XCTAssertEqual(setrlimit(fileSize, &limit), 0)
        model.recordOrStop()
        try await wait(model, "recording") { model.recording == .on }
        try await wait(model, "ended by itself") { model.recording == .off }
        XCTAssertTrue(model.notice?.title.hasPrefix("Vocals 1 ended early: the disk") ?? false, "\(model.notice as Any)")
        XCTAssertEqual(model.song?.takes.map(\.name), ["Vocals 1"])
        try await wait(model, "stopped") { !model.playing }
    }

    #if os(Linux)
        private let fileSize = __rlimit_resource_t(RLIMIT_FSIZE.rawValue)
    #else
        private let fileSize = RLIMIT_FSIZE
    #endif

    func testRecordInputsAreRememberedAndChangingThemKeepsTheRest() async throws {
        do {
            let model = try await studio("Stereo")
            XCTAssertEqual(model.recordChoices.count, 15)
            XCTAssertEqual(model.describe(inputs: [0]), "Input 1 (Keyboard or other line)")
            XCTAssertEqual(model.describe(inputs: [2, 3]), "Inputs 3 + 4, stereo")
            model.setHeard(true, input: 5)
            try await wait(model, "heard") { model.heard == [5] }
            model.playOrStop()
            try await wait(model, "bar 2") { model.position.bar == 2 }
            model.playOrStop()
            try await wait(model, "stopped") { !model.playing }
            // A slow machine may have played past bar 2 by now.
            let stoppedIn = model.position.bar
            model.setRecordInputs([2, 3])
            try await wait(model, "opened again") {
                model.isReady && model.heard == [5] && model.position.bar == stoppedIn
            }
            model.setRecordInputs([99])
            XCTAssertEqual(model.recordInputs, [2, 3])
            model.recordOrStop()
            try await wait(model, "recording") { model.recording == .on }
            XCTAssertEqual(model.position.bar, stoppedIn)
            try await wait(model, "a beat on") { model.position.beat == 3 }
            // Quitting ends the take and saves it.
            var quit: String?? = nil
            model.finish { quit = $0 }
            try await wait(model, "saved") { quit != nil }
            XCTAssertEqual(quit, .some(nil))
            XCTAssertEqual(model.song?.takes.count, 1)
        }
        let model = try makeModel()
        XCTAssertEqual(model.recordInputs, [2, 3])
        model.openLastSong()
        try await wait(model, "opened") { model.song != nil }
        XCTAssertEqual(model.song?.takes.map(\.name), ["Vocals 1"])
        XCTAssertEqual(model.takeName, "Vocals 2")
    }

    /// As when an interface has fewer inputs at the song's sample rate.
    func testAnInputTheInterfaceLacksOnlyStopsRecording() async throws {
        do {
            let model = try await studio("Fewer")
            model.setRecordInputs([2])
            try await wait(model, "opened again") { model.isReady }
        }
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        let key = "recordInputs"
        let saved = try XCTUnwrap(settings.dictionary(forKey: key) as? [String: [Int]])
        settings.set(saved.mapValues { _ in [40] }, forKey: key)

        let model = try makeModel()
        try await wait(model, "opened all the same") { model.isReady }
        XCTAssertEqual(model.recordInputs, [40])
        model.openLastSong()
        try await wait(model, "song") { model.song != nil }
        model.keepWhatIPlayed()
        try await wait(model, "nothing kept") { !model.keeping }
        XCTAssertEqual(
            model.message, "Nothing to keep: this interface doesn't have the input you chose. Choose another.")
        model.recordOrStop()
        XCTAssertEqual(model.recording, .off)
        XCTAssertEqual(
            model.message, "Can't record: this interface doesn't have the input you chose. Choose another.")
        model.playOrStop()
        try await wait(model, "playing") { model.playing }
        model.playOrStop()
        try await wait(model, "stopped") { !model.playing }
        model.setRecordInputs([0])
        try await wait(model, "opened with the other") { model.isReady }
        model.recordOrStop()
        try await wait(model, "recording") { model.recording == .on }
        model.recordOrStop()
        try await wait(model, "over") { model.recording == .off }
    }

    // MARK: The timeline

    func testRecordingsAreOnTheTimeline() async throws {
        let url = try await recordedSong("Seen", rates: [48_000])
        let model = try makeModel()
        model.openSong(at: url)
        try await wait(model, "opened") { model.song != nil }
        XCTAssertEqual(model.recordings.map(\.title), ["Take 3000"])
        XCTAssertEqual(model.recordings[0].part, model.parts[0].id)
        // Two seconds at 120 are one bar of the twelve.
        XCTAssertEqual(model.recordings[0].to, 1, accuracy: 1e-6)
        let timeline = Timeline(width: 1200, height: 600)
        try await wait(model, "its outline") { model.outlinesRead == 1 }
        // As wide as a bar, and one point each.
        let columns = { model.background(of: timeline).filter { $0.frame.z == 1 && $0.color.w == 0.9 }.count }
        XCTAssertEqual(columns(), 100)
        XCTAssertNil(model.recordings[0].problem)

        // A piece that is not the next one, or of a recording undone meanwhile.
        let take = try XCTUnwrap(model.song?.takes.first)
        var gone = take
        gone.id = 1
        for (take, first) in [(take, 0), (take, 4096), (gone, 0)] {
            model.took(.success([.zero]), of: take, from: first, opened: model.songsOpened)
        }
        XCTAssertEqual(model.outlinesRead, 1)

        // It lasts as long at any tempo, so it takes up more bars.
        model.setTempo("240")
        XCTAssertEqual(model.recordings[0].to, 2, accuracy: 1e-6)
        XCTAssertEqual(columns(), 200)
        XCTAssertEqual(model.outlinesRead, 1, "read again for nothing")
        model.undo()
        XCTAssertEqual(model.recordings[0].to, 1, accuracy: 1e-6)

        model.newSong(at: try songURL("Empty"))
        try await wait(model, "another") { model.song?.title == "Empty" }
        XCTAssertEqual(model.recordings, [])
    }

    func testTheCursorDoesWhatThePlaceItIsAtSays() async throws {
        let model = try makeModel()
        model.openSong(at: try await recordedSong("Shaped", rates: [48_000]))
        try await wait(model, "opened") { model.song != nil }
        // One bar, 100 points wide, in the first of six lanes.
        let timeline = Timeline(width: 1200, height: 600)
        let block = { try XCTUnwrap(model.recordings.first) }
        let clip = { try XCTUnwrap(model.song?.clips.first) }
        func drag(_ from: (Double, Double), _ to: (Double, Double), freely: Bool = false, letGo: Bool = true) throws {
            let grip = try XCTUnwrap(model.grip(atX: from.0, y: from.1, on: timeline))
            // In more than one step, as a hand does.
            let half = ((from.0 + to.0) / 2, (from.1 + to.1) / 2)
            model.drag(grip, from: from, to: half, on: timeline, freely: freely)
            model.drag(grip, from: from, to: to, on: timeline, freely: freely)
            if letGo { model.letGo() }
        }
        let handles: [(Double, Double, Grip.Handle?)] = [
            (3, 8, .fadeIn), (97, 8, .fadeOut), (3, 80, .start), (97, 80, .end), (50, 59, .level),
            (50, 8, .move), (50, 80, .move), (150, 50, nil), (50, 150, nil), (-1, 50, nil), (50, 700, nil),
        ]
        for (x, y, handle) in handles {
            XCTAssertEqual(model.grip(atX: x, y: y, on: timeline)?.handle, handle, "\(x), \(y)")
        }
        let old = model.song

        // Two beats and a bit later is two beats, seen before it is let go of.
        try drag((50, 80), (107, 85), letGo: false)
        XCTAssertEqual(try block().from, 0.5, accuracy: 1e-6)
        XCTAssertEqual(model.held?.handle, .move)
        XCTAssertNotNil(model.dragText)
        XCTAssertEqual(model.song, old, "not changed yet")
        model.letGo()
        XCTAssertNil(model.held)
        XCTAssertEqual(try block().from, 0.5, accuracy: 1e-6)
        XCTAssertEqual(try block().to, 1.5, accuracy: 1e-6)
        XCTAssertEqual(model.undoLabel, "Moved Take 3000")
        XCTAssertNil(model.message)
        // Back to where it was with Escape, whatever the hand still does.
        try drag((100, 80), (300, 80), letGo: false)
        XCTAssertTrue(model.press(.escape, typing: false))
        XCTAssertEqual(try block().from, 0.5, accuracy: 1e-6)
        let grip = Grip(handle: .move, block: try block())
        model.drag(grip, from: (100, 80), to: (400, 80), on: timeline)
        model.letGo()
        XCTAssertEqual(try block().from, 0.5, accuracy: 1e-6)
        // Not to the beat with Option.
        try drag((100, 80), (107, 80), freely: true)
        XCTAssertEqual(try block().from, 0.57, accuracy: 1e-3)
        model.undo()
        model.undo()
        XCTAssertEqual(try block().from, 0)

        // Its last beat goes, and comes back; there is no more than that.
        try drag((97, 80), (70, 80))
        XCTAssertEqual(try block().to, 0.75, accuracy: 1e-6)
        try drag((72, 80), (190, 80))
        XCTAssertEqual(try block().to, 1, accuracy: 1e-6)
        // A quarter of a second is an eighth of the bar.
        try drag((3, 8), (12.5, 8), letGo: false)
        XCTAssertEqual(model.dragText, "Fade in 0.25 s")
        model.letGo()
        XCTAssertEqual(Double(try clip().fadeInFrames), 12_000, accuracy: 2)
        // Heard as it moves, and one undo step.
        try drag((50, 59), (50, 79), letGo: false)
        XCTAssertEqual(try clip().gainCentiDb, -500)
        XCTAssertEqual(model.dragText, "−5.0 dB")
        model.letGo()
        model.undo()
        XCTAssertEqual(try clip().gainCentiDb, 0)
        try drag((50, 59), (50, 79), letGo: false)
        XCTAssertTrue(model.press(.escape, typing: false))
        model.letGo()
        XCTAssertEqual(try clip().gainCentiDb, 0)

        model.split(try block(), atX: 52, on: timeline)
        XCTAssertEqual(model.recordings.map(\.from), [0, 0.5])
        model.takeOut(try block())
        // It fades in just before the beat now that it begins there.
        XCTAssertEqual(model.recordings.count, 1)
        XCTAssertEqual(try block().from, 0.495, accuracy: 1e-3)
        XCTAssertEqual(model.song?.takes.count, 1)
        // Drawn out over all of it again, as it was recorded.
        try drag((53, 80), (3, 80))
        XCTAssertEqual(model.recordings.map(\.from), [0])
    }

    func testRecordingsAreSortedIntoLanes() async throws {
        let model = try makeModel()
        model.openSong(at: try await recordedSong("Stacked", rates: [48_000]))
        try await wait(model, "opened") { model.song != nil }
        let vocals = model.parts[0]
        let lanes = { model.lanes(of: vocals) }
        let clip = { try XCTUnwrap(model.song?.clips.first) }
        let block = { (row: TimelineRow.ID) in try XCTUnwrap(model.recordings.first { $0.row == row }) }
        XCTAssertEqual(model.laneIdeas(for: vocals).first?.voice, .lead)
        XCTAssertEqual(lanes(), [])
        let before = model.song

        // Two doubles go to the sides by themselves.
        for _ in 0..<2 { model.addLane("Double", voice: .double, to: vocals) }
        XCTAssertNil(model.message)
        XCTAssertTrue(model.showsLanes(of: vocals))
        XCTAssertEqual(lanes().map(\.name), ["Double", "Double 2"])
        XCTAssertEqual(lanes().map(\.placeText), ["80% left", "80% right"])
        XCTAssertNil(model.pair(in: vocals), "voices have a slider each")
        model.setVoice(nil, of: lanes()[1])
        XCTAssertEqual(lanes().map(\.placeText), ["Middle", "Middle"])
        model.undo()
        model.rename(lanes()[0], to: " Low double ")
        XCTAssertEqual(lanes()[0].name, "Low double")

        // The recording moves over, stays where it was in time, and back.
        let at = try clip().at
        XCTAssertNotNil(at)
        let move = try XCTUnwrap(model.laneMoves(of: try block(.loose(vocals.id))).first)
        model.move(move, to: lanes()[1])
        XCTAssertEqual(try clip().lane, lanes()[1].id)
        XCTAssertEqual(try clip().at, at)
        XCTAssertEqual(model.undoLabel, "Moved Take 3000 to Double 2")
        XCTAssertEqual(lanes().map(\.isEmpty), [true, false])
        XCTAssertNil(model.recordings.first { $0.row == .loose(vocals.id) })
        XCTAssertEqual(try block(.lane(lanes()[1].id)).from, try block(.part(vocals.id)).from)

        // It is not put into the part a second time.
        XCTAssertEqual(model.takes.first?.inLane, "Double 2")
        let song = model.song
        model.choose(take: try clip().take)
        XCTAssertEqual(model.song, song)
        XCTAssertTrue(model.message?.contains("Double 2") == true, model.message ?? "nothing said")

        // A slider's way is one step to undo.
        model.holdLevel(true)
        for share in [110.0, 131, 149] { model.moveShare(of: lanes()[1], to: share) }
        model.holdLevel(false)
        XCTAssertEqual(lanes()[1].shareText, "150%")
        model.undo()
        XCTAssertEqual(lanes()[1].share, 100)

        // With the cursor in its lane it is trimmed there.
        let timeline = Timeline(width: 1200, height: model.height(available: 600))
        let row = try XCTUnwrap(model.rows(available: 600).first { $0.id == .lane(lanes()[1].id) })
        let grip = try XCTUnwrap(model.grip(atX: 97, y: row.top + 20, on: timeline))
        XCTAssertEqual(grip.handle, .end)
        model.drag(grip, from: (97, row.top + 20), to: (72, row.top + 20), on: timeline)
        XCTAssertTrue(model.held?.block.isInLane == true)
        model.letGo()
        XCTAssertEqual(try block(.lane(lanes()[1].id)).to, 0.75, accuracy: 1e-6)
        XCTAssertEqual(try clip().lane, lanes()[1].id)
        model.undo()

        // A lane goes without what is in it.
        model.remove(lanes()[1])
        XCTAssertEqual(lanes().count, 1)
        XCTAssertNil(try clip().lane)
        XCTAssertEqual(try clip().at, at)
        model.undo()
        XCTAssertEqual(try clip().lane, lanes()[1].id)

        // From Cmd+K, and to a lane made for it.
        model.run(.toLane(lanes()[0].id))
        XCTAssertEqual(try clip().lane, lanes()[0].id)
        let there = try XCTUnwrap(model.laneMoves(of: try block(.part(vocals.id))).first)
        model.moveToNewLane(there)
        XCTAssertEqual(lanes().last?.name, "Take 3000")
        XCTAssertEqual(try clip().lane, lanes().last?.id)
        model.run(.lanes(vocals.id))
        XCTAssertFalse(model.recordings.contains(where: \.isInLane))
        while model.undoLabel != nil, model.song != before { model.undo() }
        XCTAssertEqual(model.song, before)
    }

    func testTwoMicrophonesAreBlendedWithOneSlider() async throws {
        let model = try makeModel()
        model.newSong(at: try songURL("Blend"))
        try await wait(model, "made") { model.song != nil }
        let guitar = model.parts[1]
        for idea in model.laneIdeas(for: guitar).prefix(2) { model.addLane(idea.name, to: guitar) }
        let pair = try XCTUnwrap(model.pair(in: guitar))
        XCTAssertEqual([pair.one.name, pair.other.name], ["Neck mic", "Body mic"])
        XCTAssertEqual(model.balance(of: guitar), 50)
        model.holdLevel(true)
        for value in [60.0, 75, 80.4] { model.moveBalance(of: guitar, to: value) }
        model.holdLevel(false)
        XCTAssertEqual(model.balance(of: guitar), 80, accuracy: 1e-9)
        XCTAssertEqual(model.lanes(of: guitar).map(\.share), [40, 160])
        model.undo()
        XCTAssertEqual(model.balance(of: guitar), 50)
        XCTAssertEqual(model.lanes(of: guitar).count, 2)
    }

    func testTheRecordingAtThePlayheadIsChangedFromTheKeyboard() async throws {
        let model = try makeModel()
        model.nudge(.split)
        XCTAssertNotNil(model.message)
        model.openSong(at: try await recordedSong("Nudged", rates: [48_000]))
        try await wait(model, "opened") { model.song != nil && model.message == nil }
        XCTAssertEqual(model.recordingHere?.title, "Take 3000")
        model.nudge(.louder)
        model.nudge(.louder)
        model.nudge(.softer)
        XCTAssertEqual(model.song?.clips.first?.gainCentiDb, 100)
        model.nudge(.later)
        XCTAssertEqual(model.recordings.first?.from ?? 0, 0.25, accuracy: 1e-6)
        // Nothing is at the playhead now.
        XCTAssertNil(model.recordingHere)
        model.nudge(.earlier)
        XCTAssertEqual(model.message, "There is no recording of Vocals at the playhead.")
        model.undo()
        model.nudge(.takeOut)
        XCTAssertEqual(model.song?.clips.count, 0)
        XCTAssertEqual(model.song?.takes.count, 1)
    }

    /// Intro 4 bars, Verse 16, Chorus 8: in 4/4 at 240, a bar a second.
    private func sectionedSong(_ name: String) async throws -> URL {
        let url = try await recordedSong(name, rates: [44_100])
        let project = url.appendingPathComponent("project.json")
        var text = try String(contentsOf: project, encoding: .utf8)
        let sections = [("Intro", 4), ("Verse", 16), ("Chorus", 8)].enumerated().map {
            #"{"id": \#(2000 + $0), "name": "\#($1.0)", "length_ticks": \#($1.1 * 3840)}"#
        }
        for (from, to) in [
            (#""sections": []"#, #""sections": [\#(sections.joined(separator: ","))]"#),
            (#""order": []"#, #""order": [2000, 2001, 2002]"#), ("120000", "240000"),
        ] {
            XCTAssertTrue(text.contains(from), from)
            text = text.replacingOccurrences(of: from, with: to)
        }
        try Data(text.utf8).write(to: project)
        return url
    }

    func testGoingToASectionMovesThePlayheadToItsFirstClick() async throws {
        let url = try await sectionedSong("Jumps")
        let model = try makeModel()
        try await openSimulated(model)
        model.openSong(at: url)
        try await wait(model, "at the song's rate") {
            model.song != nil && model.isReady && model.transport.sampleRate == 44_100
        }
        XCTAssertEqual(model.sections.map(\.firstBar), [1, 5, 21])
        XCTAssertEqual(model.songBars, 28)

        model.go(to: model.sections[2])
        XCTAssertEqual(model.viewStart, 20, "the view waits for the engine")
        for _ in 0..<3 {
            model.tick()
            XCTAssertEqual(model.viewStart, 20, "the view went back to the old playhead")
        }
        try await wait(model, "the chorus") { model.position == SongPosition(bar: 21, beat: 1) }
        XCTAssertEqual(model.transport.frame, 20 * 44_100)
        XCTAssertTrue(model.following)

        model.goToPreviousSection()
        try await wait(model, "the verse") { model.position == SongPosition(bar: 5, beat: 1) }
        XCTAssertEqual(model.viewStart, 4)
        // One after the other, before the engine has moved.
        model.goToPreviousSection()
        model.goToNextSection()
        model.goToNextSection()
        try await wait(model, "the chorus again") { model.position.bar == 21 }
        model.goToNextSection()
        XCTAssertEqual(model.viewStart, 20, "there is none after the last")

        // A bar in view moves the playhead only, and Play goes on from there.
        model.go(toBar: 23)
        XCTAssertEqual(model.viewStart, 20)
        try await wait(model, "bar 23") { model.position.bar == 23 }
        model.playOrStop()
        try await wait(model, "bar 24") { model.position.bar == 24 }
        model.run(Command(title: "", action: .section(2001)))
        try await wait(model, "the verse, still playing") { model.position.bar == 5 && model.playing }
        XCTAssertEqual(model.viewStart, 4)
    }

    func testScrollingLeavesThePlayheadBehindUntilAskedBack() async throws {
        let url = try await sectionedSong("Scrolls")
        let model = try makeModel()
        try await openSimulated(model)
        model.openSong(at: url)
        try await wait(model, "ready") {
            model.song != nil && model.isReady && model.transport.sampleRate == 44_100
        }
        model.scroll(byPoints: -50, width: 1_200)
        XCTAssertEqual(model.viewStart, 0)
        XCTAssertTrue(model.following)
        model.scroll(byPoints: 250, width: 1_200)
        XCTAssertEqual(model.viewStart, 2.5, accuracy: 1e-9)
        XCTAssertFalse(model.following)
        XCTAssertTrue(model.recordings.isEmpty, "the recording is one bar long")
        for _ in 0..<5 { model.tick() }
        XCTAssertEqual(model.viewStart, 2.5, accuracy: 1e-9)
        XCTAssertEqual(model.position, SongPosition(bar: 1, beat: 1))
        model.scroll(byPoints: 1e6, width: 1_200)
        XCTAssertEqual(model.viewStart, 27, "the last bar still shows")
        model.showPlayhead()
        XCTAssertEqual(model.viewStart, 0)
        XCTAssertTrue(model.following)
        XCTAssertEqual(model.recordings.count, 1)

        // Followed again once Play reaches what shows, and past its end.
        model.scroll(byPoints: 200, width: 1_200)
        model.playOrStop()
        try await wait(model, "caught up") { model.following }
        XCTAssertEqual(model.viewStart, 2, accuracy: 1e-9)
        model.go(toBar: 14)
        try await wait(model, "the last bar in view") { model.position.bar == 14 }
        XCTAssertEqual(model.viewStart, 2, accuracy: 1e-9)
        try await wait(model, "turned") { model.position.bar == 15 }
        XCTAssertEqual(model.viewStart, 14)

        // A shorter song leaves nothing out of reach, and another starts anew.
        model.newSong(at: try songURL("Fresh"))
        try await wait(model, "another") { model.song?.title == "Fresh" }
        XCTAssertEqual(model.viewStart, 0)
        XCTAssertTrue(model.sections.isEmpty)
    }

    func testWithoutAnInterfaceASectionIsStillShown() async throws {
        let model = try makeModel()
        model.openSong(at: try await sectionedSong("Silent"))
        try await wait(model, "opened") { model.song != nil }
        model.go(to: model.sections[2])
        XCTAssertNotNil(model.message)
        for _ in 0..<5 { model.tick() }
        XCTAssertEqual(model.viewStart, 20)
        XCTAssertFalse(model.following)
    }

    func testARecordingThatIsMissingSaysSoOnTheTimeline() async throws {
        let url = try await recordedSong("Lost", rates: [48_000, 48_000])
        try FileManager.default.removeItem(at: url.appendingPathComponent("Audio/Take 3002.wav"))
        let model = try makeModel()
        model.openSong(at: url)
        try await wait(model, "both looked at") { model.outlinesRead == 2 }
        XCTAssertEqual(model.recordings.map(\.title), ["Take 3000 and 1 more: 1 can't be played"])
        XCTAssertEqual(model.recordings[0].problem, "“Take 3002” can't be played: its file is missing.")
        // Nothing keeps trying.
        for _ in 0..<20 {
            model.tick()
            try await Task.sleep(nanoseconds: 5_000_000)
        }
        XCTAssertEqual(model.outlinesRead, 2)
    }

    func testSamplesThatAreGoneAreExplained() async throws {
        let url = try await recordedSong("Samples", rates: [48_000])
        let project = url.appendingPathComponent("project.json")
        let read = try JSONSerialization.jsonObject(with: Data(contentsOf: project))
        var document = try XCTUnwrap(read as? [String: Any])
        var written = try XCTUnwrap(document["song"] as? [String: Any])
        var parts = try XCTUnwrap(written["parts"] as? [[String: Any]])
        parts[0]["instrument"] = ["kind": "sampler", "settings": ["library": "/Nowhere/Piano.sfz"]]
        written["parts"] = parts
        document["song"] = written
        try JSONSerialization.data(withJSONObject: document).write(to: project)
        let model = try makeModel()
        try await openSimulated(model)
        model.openSong(at: url)
        try await wait(model, "told") { model.notice != nil }
        XCTAssertEqual(model.notice?.title, "The samples for an instrument can't be played.")
        XCTAssertEqual(
            model.notice?.detail, "The samples in /Nowhere/Piano.sfz cannot be played (it is not there).")
    }

    func testRecordingsAtDifferentRatesPlayTogether() async throws {
        let url = try await recordedSong("Mixed", rates: [44_100, 48_000])
        let model = try makeModel()
        try await openSimulated(model)
        model.openSong(at: url)
        try await wait(model, "opened") { model.song != nil && model.isReady }
        model.playOrStop()
        try await wait(model, "the recordings") { model.level.verdict == .good }
        XCTAssertNil(model.notice)
        XCTAssertNil(model.message)
    }

    func testRecordingsThatCannotBePlayedAreExplained() async throws {
        let url = try await recordedSong("Odd", rates: [32_000])
        let model = try makeModel()
        try await openSimulated(model)
        model.openSong(at: url)
        // Its file, which is no recording to Tonewood either, comes first.
        try await wait(model, "told") {
            if model.notice?.title == "A recording is missing." { model.fix(.dismiss) }
            return model.notice?.title == "This song's recordings can't be played."
        }
        XCTAssertTrue(model.notice?.detail.contains("(32000 Hz)") ?? false, model.notice?.detail ?? "none")
        model.fix(.dismiss)
        XCTAssertNil(model.notice)
        // An edit does not bring it back, and the click still plays.
        model.setTempo("240")
        model.playOrStop()
        try await wait(model, "bar 2") { model.position.bar == 2 }
        XCTAssertNil(model.notice)
    }
}
