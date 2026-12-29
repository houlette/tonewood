import AppKit
import SwiftUI
import TonewoodShell

/// The app. `--simulated` offers the simulated interface, to look around
/// without a real one.
public struct TonewoodMain: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    public init() {}

    public var body: some Scene {
        Window("Tonewood", id: "main") {
            RootView(model: delegate.model)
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
    private var timer: Timer?
    private var keys: Any?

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
        keys = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [model] event in
            MainActor.assumeIsolated { handle(event, model) } ? nil : event
        }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
}

/// Space plays whatever has the focus, and the palette's keys never reach the
/// text field.
@MainActor
private func handle(_ event: NSEvent, _ model: AppModel) -> Bool {
    let modifiers = event.modifierFlags.intersection([.command, .option, .control, .shift])
    guard modifiers.isEmpty else { return false }
    let typing = event.window?.firstResponder is NSText
    // Text still being composed, as in Japanese, needs these keys itself.
    if let client = event.window?.firstResponder as? NSTextInputClient, client.hasMarkedText() { return false }
    let key: AppModel.Key
    switch event.keyCode {
    case 49: key = .space
    case 53: key = .escape
    case 36, 76: key = .enter
    case 126: key = .up
    case 125: key = .down
    default: return false
    }
    return model.press(key, typing: typing, repeated: event.isARepeat)
}

private struct ShellCommands: Commands {
    var model: AppModel

    var body: some Commands {
        CommandGroup(replacing: .newItem) {}
        CommandGroup(before: .toolbar) {
            ForEach(Lens.allCases) { lens in
                Button(lens.title) { model.go(to: lens) }
                    .keyboardShortcut(KeyEquivalent(Character("\(lens.rawValue)")))
            }
            Divider()
            Button("Find a Command…") { model.togglePalette() }.keyboardShortcut("k")
            Divider()
        }
        CommandMenu("Transport") {
            Button(model.playing ? "Stop" : "Play") { model.playOrStop() }
            Button("Go to the Start") { model.goToStart() }
            Divider()
            Button("Set Up Inputs and Outputs…") { model.setUp() }
        }
    }
}
