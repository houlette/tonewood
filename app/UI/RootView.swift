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
                case .write: WriteView()
                case .track: TrackView(model: model)
                case .sculpt: SculptView(model: model)
                case .stage: StageView()
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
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
            }
        }
        .overlay {
            if model.palette != nil { PaletteView(model: model) }
        }
        .sheet(isPresented: $model.settingUp) { SetupView(model: model) }
        .preferredColorScheme(.dark)
        .frame(minWidth: 1100, minHeight: 640)
    }
}

struct TopBar: View {
    var model: AppModel
    @State private var showsHeadphones = false

    var body: some View {
        HStack(spacing: 8) {
            Text("Untitled song").font(.system(size: 13, weight: .semibold)).padding(.trailing, 4)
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
                .disabled(!model.isReady)
                .help("Play or stop (Space)")
            Button("○ Record") {}
                .buttonStyle(ShellButtonStyle())
                .disabled(true)
                .help("Recording isn't in the app yet")
            Text(model.position.description)
                .font(.system(size: 13, weight: .semibold, design: .monospaced))
                .frame(minWidth: 72, minHeight: 28)
                .background(Theme.deep, in: RoundedRectangle(cornerRadius: 6))
                .accessibilityLabel("Bar \(model.position.bar), beat \(model.position.beat)")

            Spacer(minLength: 8)
            if model.simulated { Chip(text: "Simulated interface, no sound", warns: true) }
            Button("Headphones ▾") { showsHeadphones.toggle() }
                .buttonStyle(ShellButtonStyle())
                .popover(isPresented: $showsHeadphones, arrowEdge: .bottom) {
                    HeadphonesView(model: model) { showsHeadphones = false }
                }
            Button("⌘K") { model.togglePalette() }
                .buttonStyle(ShellButtonStyle())
                .help("Find a command (⌘K)")
                .accessibilityLabel("Commands")
        }
        .lineLimit(1)
        .padding(.horizontal, 12)
        .frame(height: 48)
        .background(Theme.base)
        .overlay(alignment: .bottom) { Theme.border.frame(height: 1) }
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
        .help("\(lens.title) (⌘\(lens.rawValue))")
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
                Button(offered == .reopen ? "Connect again" : "Set up…") { fix(offered) }
                    .buttonStyle(ShellButtonStyle())
            }
        }
        .font(.system(size: 13))
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(Theme.amber.opacity(0.1))
        .overlay(alignment: .bottom) { Theme.amber.opacity(0.5).frame(height: 1) }
    }
}
