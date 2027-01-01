import AVFoundation
import AppKit
import CoreAudio
import SwiftUI
import TonewoodShell
import UniformTypeIdentifiers

/// The app. `--simulated` offers the simulated interface, to look around
/// without a real one.
public struct TonewoodMain: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    public init() {}

    public var body: some Scene {
        Window("Tonewood", id: "main") {
            RootView(model: delegate.model)
                .onOpenURL { delegate.model.openSong(at: $0) }
        }
        .defaultSize(width: 1470, height: 890)
        .commands { ShellCommands(model: delegate.model) }
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    let model = AppModel(
        engine: Engine(simulated: CommandLine.arguments.contains("--simulated")),
        settings: .standard, labelFile: AppModel.defaultLabelFile)
    private let speaker = Speaker()
    private var timer: Timer?
    private var keys: Any?
    private var leaving: Any?

    func applicationDidFinishLaunching(_ notification: Notification) {
        // Started from a terminal, the app would otherwise stay behind it.
        NSApp.setActivationPolicy(.regular)
        NSApp.activate()
        let timer = Timer(timeInterval: 1 / 30, repeats: true) { [model] _ in
            MainActor.assumeIsolated { model.tick() }
        }
        // Common, so that it goes on while a menu is open or a slider dragged.
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
        model.ask = { [model] in ask($0, model) }
        // macOS asks by itself the first time; afterwards inputs are silent.
        model.mayRecord = {
            let answer = AVCaptureDevice.authorizationStatus(for: .audio)
            return answer != .denied && answer != .restricted
        }
        model.standIn = { AudioDevice.mac(in: $0) }
        watchDevices { [model] in model.devicesChanged() }
        model.speak = { [speaker] in speaker.say($0, heard: $1) }
        // Unless the app was started by opening another song.
        model.openLastSong()
        keys = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .keyUp]) { [model] event in
            MainActor.assumeIsolated {
                if event.type == .keyDown { return handle(event, model) }
                model.releaseTypedKey(event.keyCode)
                return false
            } ? nil : event
        }
        // A key let go in another window or app is never told.
        leaving = NotificationCenter.default.addObserver(
            forName: NSWindow.didResignKeyNotification, object: nil, queue: .main
        ) { [model] _ in
            MainActor.assumeIsolated { model.letGoOfTypedKeys() }
        }
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        if let url = urls.first(where: \.isFileURL) { model.openSong(at: url) }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard model.song != nil else { return .terminateNow }
        model.finish { problem in
            let quits = problem.map(quitsAnyway) ?? true
            sender.reply(toApplicationShouldTerminate: quits)
            // Closing the window asks to quit too, and it is needed again.
            if !quits { sender.windows.first(where: \.canBecomeMain)?.makeKeyAndOrderFront(nil) }
        }
        return .terminateLater
    }
}

/// Calls `changed` whenever an audio device comes or goes, for as long as the app runs.
@MainActor
private func watchDevices(_ changed: @escaping @MainActor () -> Void) {
    var list = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyDevices, mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain)
    AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &list, .main) { _, _ in
        MainActor.assumeIsolated { changed() }
    }
}

@MainActor
private func quitsAnyway(_ problem: String) -> Bool {
    let alert = NSAlert()
    alert.alertStyle = .critical
    alert.messageText = "Your latest changes aren't saved."
    alert.informativeText = "They will be lost if you quit now. \(problem)"
    alert.addButton(withTitle: "Cancel")
    alert.addButton(withTitle: "Quit Anyway").hasDestructiveAction = true
    return alert.runModal() == .alertSecondButtonReturn
}

@MainActor
private func ask(_ question: AppModel.FileQuestion, _ model: AppModel) {
    let type = UTType("com.houlette.tonewood.song") ?? UTType(filenameExtension: "songproj", conformingTo: .package)
    switch question {
    case .newSong:
        let panel = NSSavePanel()
        panel.title = "New Song"
        panel.prompt = "Create"
        panel.nameFieldLabel = "Song name:"
        panel.nameFieldStringValue = "New Song"
        panel.allowedContentTypes = type.map { [$0] } ?? []
        guard panel.runModal() == .OK, let url = panel.url else { return }
        model.newSong(at: url.pathExtension == "songproj" ? url : url.appendingPathExtension("songproj"))
    case .openSong:
        let panel = NSOpenPanel()
        panel.allowedContentTypes = type.map { [$0] } ?? []
        // For a Mac that does not know yet that song folders are files.
        panel.canChooseDirectories = true
        guard panel.runModal() == .OK, let url = panel.url else { return }
        model.openSong(at: url)
    }
}

/// Space plays, R records and Shift-R tries again whatever has the focus, and the palette's
/// keys never reach the text field. While the Mac's keyboard plays, its letters are notes.
@MainActor
private func handle(_ event: NSEvent, _ model: AppModel) -> Bool {
    // A file dialog has the keyboard to itself.
    guard NSApp.modalWindow == nil else { return false }
    let modifiers = event.modifierFlags.intersection([.command, .option, .control, .shift])
    guard modifiers.isEmpty || modifiers == .shift else { return false }
    let typing = event.window?.firstResponder is NSText
    // Text still being composed, as in Japanese, needs these keys itself.
    if let client = event.window?.firstResponder as? NSTextInputClient, client.hasMarkedText() { return false }
    if modifiers.isEmpty, model.pressTypedKey(event.keyCode, typing: typing, repeated: event.isARepeat) {
        return true
    }
    let key: AppModel.Key
    // By letter, which is not in the same place on every keyboard.
    let isR = event.charactersIgnoringModifiers?.lowercased() == "r"
    switch event.keyCode {
    case _ where modifiers == .shift:
        guard isR else { return false }
        key = .retake
    case 49: key = .space
    case 53: key = .escape
    case 36, 76: key = .enter
    case 126: key = .up
    case 125: key = .down
    default:
        guard isR else { return false }
        key = .record
    }
    return model.press(key, typing: typing, repeated: event.isARepeat)
}

private struct ShellCommands: Commands {
    var model: AppModel

    /// Undo belongs to a text field while one is being typed in.
    @MainActor private var typing: UndoManager? {
        (NSApp.keyWindow?.firstResponder as? NSText)?.undoManager
    }

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            Button("New Song…") { model.ask?(.newSong) }.keyboardShortcut("n")
            Button("Open…") { model.ask?(.openSong) }.keyboardShortcut("o")
            Menu("Open Recent") {
                ForEach(model.recentSongs, id: \.self) { url in
                    Button(AppModel.name(of: url)) { model.openSong(at: url) }
                }
            }
            .disabled(model.recentSongs.isEmpty)
            Divider()
            Button("Save") { model.save() }.keyboardShortcut("s").disabled(model.song == nil)
        }
        CommandGroup(replacing: .undoRedo) {
            Button(model.undoLabel.map { "Undo: \($0)" } ?? "Undo") {
                if let typing { typing.undo() } else { model.undo() }
            }
            .keyboardShortcut("z")
            Button(model.redoLabel.map { "Redo: \($0)" } ?? "Redo") {
                if let typing { typing.redo() } else { model.redo() }
            }
            .keyboardShortcut("z", modifiers: [.command, .shift])
        }
        CommandGroup(before: .toolbar) {
            ForEach(Lens.allCases) { lens in
                Button(lens.title) { model.go(to: lens) }
                    .keyboardShortcut(KeyEquivalent(Character("\(lens.rawValue)")))
            }
            Divider()
            Button("Find a Command…") { model.togglePalette() }.keyboardShortcut("k")
            Divider()
        }
        CommandMenu("Part") {
            let part = model.part
            Group {
                Button("\(part.muted ? "Unmute" : "Mute") \(part.name)") { model.run(.mute(part.id, !part.muted)) }
                    .keyboardShortcut("m", modifiers: [.command, .shift])
                Button(part.solo ? "Stop Soloing \(part.name)" : "Solo \(part.name)") {
                    model.run(.solo(part.id, !part.solo))
                }
                .keyboardShortcut("s", modifiers: [.command, .shift])
                Button("Turn Up \(part.name)") { model.run(.louder(part.id)) }
                    .keyboardShortcut(.upArrow, modifiers: [.command, .option])
                Button("Turn Down \(part.name)") { model.run(.quieter(part.id)) }
                    .keyboardShortcut(.downArrow, modifiers: [.command, .option])
                Divider()
                Button("Split the Recording at the Playhead") { model.run(.nudge(.split)) }
                    .keyboardShortcut("t")
            }
            .disabled(model.song == nil)
        }
        CommandMenu("Transport") {
            Button(model.playing ? "Stop" : "Play") { model.playOrStop() }
            Button(model.recording == .off ? "Record" : "Stop Recording") { model.recordOrStop() }
            Button("Try Again") { model.retake() }.disabled(model.song == nil)
            Toggle("Repeat the Chosen Bars", isOn: Binding { model.repeats } set: { model.setRepeats($0) })
                .disabled(model.stretch == nil || model.recording != .off)
            Button("Forget the Chosen Bars") { model.forgetBars() }
                .disabled(model.stretch == nil || model.recording != .off)
            Button("Keep What I Just Played") { model.keepWhatIPlayed() }
                .disabled(model.song == nil || model.keeping || model.recording != .off)
            Button(model.typedKeys == nil ? "Play Notes with the Mac's Keyboard" : "Stop Playing Notes with the Mac's Keyboard") {
                model.toggleTypedKeys()
            }
            .keyboardShortcut("k", modifiers: [.command, .shift])
            .disabled(model.song == nil)
            Button("Go to the Start") { model.goToStart() }
            Button("Go to the Next Section") { model.goToNextSection() }
                .keyboardShortcut(.rightArrow, modifiers: [.command, .option])
                .disabled(model.sections.isEmpty)
            Button("Go to the Previous Section") { model.goToPreviousSection() }
                .keyboardShortcut(.leftArrow, modifiers: [.command, .option])
                .disabled(model.sections.isEmpty)
            Divider()
            Button("Set Up Inputs and Outputs…") { model.setUp() }
        }
    }
}
