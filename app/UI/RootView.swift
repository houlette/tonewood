import AppKit
import SwiftUI
import TonewoodShell

public struct RootView: View {
    @Bindable var model: AppModel

    public init(model: AppModel) {
        self.model = model
    }

    public var body: some View {
        VStack(spacing: 0) {
            TopBar(model: model)
            if let notice = model.notice {
                NoticeBar(notice: notice) { model.fix($0) }
            }
            Group {
                switch model.lens {
                case .write: WriteView(model: model)
                case .track: TrackView(model: model)
                case .sculpt: SculptView(model: model)
                case .stage: StageView(model: model)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            if let keys = model.typedKeys { TypedKeysStrip(model: model, keys: keys) }
        }
        .foregroundStyle(Theme.text)
        .background(Theme.deep)
        .overlay(alignment: .bottom) {
            if let message = model.message {
                Text(message)
                    .font(.system(size: 13))
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(Theme.elevated, in: Capsule())
                    .overlay(Capsule().strokeBorder(Theme.border))
                    .padding(24)
                    .padding(.bottom, model.typedKeys == nil ? 0 : TypedKeysStrip.height)
            }
        }
        .overlay {
            if model.palette != nil { PaletteView(model: model) }
        }
        .onChange(of: model.typedKeys == nil) { _, stopped in
            // A text field would take the letters.
            if !stopped { NSApp.keyWindow?.makeFirstResponder(nil) }
        }
        .sheet(isPresented: $model.settingUp) { SetupView(model: model) }
        .preferredColorScheme(.dark)
        .frame(minWidth: 1100, minHeight: 640)
    }
}

struct TopBar: View {
    var model: AppModel
    @State private var showsHeadphones = false
    @State private var showsRecordChoices = false

    var body: some View {
        HStack(spacing: 8) {
            // The only one to give way when the window is narrow.
            SongButton(model: model).padding(.trailing, 4).layoutPriority(1)
            left.fixedSize()
            Spacer(minLength: 0)
            right.fixedSize()
        }
        .lineLimit(1)
        .padding(.horizontal, 12)
        .frame(height: 48)
        .background(Theme.base)
        .overlay(alignment: .bottom) { Theme.border.frame(height: 1) }
    }

    private var left: some View {
        HStack(spacing: 8) {
            HStack(spacing: 2) {
                ForEach(Lens.allCases) { lens in
                    LensTab(lens: lens, selected: model.lens == lens) { model.go(to: lens) }
                }
            }
            .padding(2)
            .background(Theme.deep, in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Theme.border))

            Button(model.playing ? "■ Stop" : "▶ Play") { model.playOrStop() }
                .buttonStyle(ShellButtonStyle())
                .disabled(!model.isReady || model.recording == .finishing)
                .help(playHelp)
            HStack(spacing: 2) {
                Button(recordTitle) { model.recordOrStop() }
                    .buttonStyle(ShellButtonStyle(recording: model.isLive))
                    .disabled(model.recording == .finishing)
                    .help(recordHelp)
                Button("↺") { model.retake() }
                    .buttonStyle(ShellButtonStyle())
                    .disabled(!model.canRetake)
                    .help(retakeHelp)
                    .accessibilityLabel("Try again")
                Button("▾") { showsRecordChoices.toggle() }
                    .buttonStyle(ShellButtonStyle())
                    .disabled(model.recording != .off)
                    .help(model.unlessRecording("Choose the part, the input and the bars to record"))
                    .accessibilityLabel("Choose what to record")
                    .popover(isPresented: $showsRecordChoices, arrowEdge: .bottom) { RecordView(model: model) }
            }
            VStack(spacing: 2) {
                Text(model.position.description)
                    .font(.system(size: 13, weight: .semibold, design: .monospaced))
                    .help("Where the playhead is: bar \(model.position.bar), beat \(model.position.beat)")
                    .accessibilityLabel("Bar \(model.position.bar), beat \(model.position.beat)")
                // Below it, as a narrow window has no room beside it. Track has
                // bars of its own, to be read from afar.
                if model.isReady, !model.hasNoInputs, !model.recordsNotes, model.lens != .track { RecordingMeter(model: model) }
            }
            .padding(.horizontal, 6)
            .frame(minWidth: 72, minHeight: 28)
            .background(Theme.deep, in: RoundedRectangle(cornerRadius: 6))
        }
    }

    private var right: some View {
        HStack(spacing: 8) {
            if model.simulated { Chip(text: "Simulated", warns: true).help("Simulated interface, no sound") }
            if model.song != nil {
                Text(saved)
                    .font(.system(size: 12))
                    .foregroundStyle(isUnsaved ? Theme.amber : Theme.faint)
                    .frame(minWidth: 62, alignment: .trailing)
                Button("Undo") { model.undo() }
                    .buttonStyle(ShellButtonStyle())
                    .disabled(model.undoLabel == nil)
                    .help(model.undoLabel.map { "Undo: \($0) (⌘Z)" } ?? "Nothing to undo")
            }
            Button("Headphones ▾") { showsHeadphones.toggle() }
                .buttonStyle(ShellButtonStyle())
                .help("Change what you hear in your headphones: you or the band, reverb and section cues")
                .popover(isPresented: $showsHeadphones, arrowEdge: .bottom) {
                    HeadphonesView(model: model) { showsHeadphones = false }
                }
            Button("⌘K") { model.togglePalette() }
                .buttonStyle(ShellButtonStyle())
                .help("Find a command (⌘K)")
                .accessibilityLabel("Commands")
        }
    }

    private var playHelp: String {
        switch model.recording {
        case .finishing: "Wait until the take is saved"
        case .on, .countIn: "Stop recording (Space)"
        case .off:
            if !model.isReady {
                model.unlessConnecting("Set up your inputs and outputs first")
            } else {
                model.playing ? "Stop (Space)" : "Play from the playhead (Space)"
            }
        }
    }

    private var recordHelp: String {
        switch model.recording {
        case .off where model.recordsNotes:
            "Record the notes you play on \(model.part.name)\(model.stretchName.map { " in \($0) only" } ?? "") (R)"
        case .off: "Record \(model.takeName)\(model.stretchName.map { " in \($0) only" } ?? "") (R)"
        case .countIn: "Stop before the take begins (R)"
        case .on: "Stop recording and keep the take (R)"
        case .finishing: "Wait until the take is saved"
        }
    }

    private var retakeHelp: String {
        if model.canRetake, model.recordsNotes { return "Try again: take these notes out and record them anew (⇧R)" }
        if model.canRetake { return "Try again: set this take aside and record it anew (⇧R)" }
        return model.recording == .finishing
            ? "Wait until the take is saved" : "Nothing to try again: record \(model.part.name) first"
    }

    private var recordTitle: String {
        switch model.recording {
        case .off: "○ Record"
        case .countIn: "○ Cancel"
        case .on: model.punchTitle.map { "○ \($0)" } ?? model.liveTitle
        case .finishing: "Saving…"
        }
    }

    private var isUnsaved: Bool {
        if case .failed = model.saveState { true } else { false }
    }

    private var saved: String {
        switch model.saveState {
        case .saved: "✓ Saved"
        case .saving: "Saving…"
        case .failed: "⚠ Not saved"
        }
    }
}

private struct LensTab: View {
    var lens: Lens
    var selected: Bool
    var action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(lens.title)
                .font(.system(size: 13, weight: selected ? .semibold : .regular))
                .foregroundStyle(selected ? Theme.selectedText : Theme.secondary)
                .padding(.horizontal, 11)
                .frame(height: 26)
                .background(selected ? Theme.selected.opacity(0.15) : .clear, in: RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(selected ? Theme.selected : .clear))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(lens.help)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

private struct NoticeBar: View {
    var notice: AppModel.Notice
    var fix: (AppModel.Notice.Fix) -> Void

    var body: some View {
        HStack(spacing: 10) {
            Text("⚠ \(notice.title)").fontWeight(.semibold).foregroundStyle(Theme.amber)
            Text(notice.detail).foregroundStyle(Theme.secondary)
            Spacer()
            if let offered = notice.fix {
                Button(label(offered)) { fix(offered) }
                    .buttonStyle(ShellButtonStyle())
                    .help(help(offered))
            }
        }
        .font(.system(size: 13))
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(Theme.amber.opacity(0.1))
        .overlay(alignment: .bottom) { Theme.amber.opacity(0.5).frame(height: 1) }
    }

    private func help(_ fix: AppModel.Notice.Fix) -> String {
        switch fix {
        case .reopen: "Connect to your interface again"
        case .setUp: "Choose your interface, and say what is plugged into it"
        case .saveAgain: "Try to save your latest changes again (⌘S)"
        case .dismiss: "Hide this message"
        }
    }

    private func label(_ fix: AppModel.Notice.Fix) -> String {
        switch fix {
        case .reopen: "Connect again"
        case .setUp: "Set up…"
        case .saveAgain: "Try again"
        case .dismiss: "OK"
        }
    }
}
