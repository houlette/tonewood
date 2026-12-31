import SwiftUI
import TonewoodShell

/// The Cmd+K command palette. Arrows, Return and Escape come from the window's
/// key handling, since the text field would keep them.
struct PaletteView: View {
    @Bindable var model: AppModel
    @FocusState private var focused: Bool

    var body: some View {
        ZStack(alignment: .top) {
            Color.black.opacity(0.55)
                .contentShape(Rectangle())
                .onTapGesture { model.palette = nil }
                .help("Close the commands (Esc)")
            VStack(spacing: 0) {
                TextField("What do you want to do? Try “play” or “edit drums”", text: query)
                    .textFieldStyle(.plain)
                    .font(.system(size: 16))
                    .focused($focused)
                    .help("Type part of a command, choose it with ↑ and ↓, and press Return")
                    .padding(14)
                Theme.border.frame(height: 1)
                results
            }
            .frame(width: 580)
            .background(Theme.elevated)
            .clipShape(RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Theme.border))
            .shadow(radius: 24)
            .padding(.top, 100)
        }
        .onAppear { focused = true }
        .accessibilityAddTraits(.isModal)
    }

    private var query: Binding<String> {
        Binding {
            model.palette?.query ?? ""
        } set: {
            model.palette?.query = $0
        }
    }

    @ViewBuilder private var results: some View {
        let palette = model.palette ?? Palette(parts: model.parts)
        if palette.found.isEmpty {
            Text("No match for “\(palette.query)”")
                .foregroundStyle(Theme.faint)
                .padding(16)
        } else {
            ScrollViewReader { scroll in
                ScrollView {
                    VStack(spacing: 2) {
                        ForEach(palette.found) { command in
                            row(command, chosen: command == palette.chosen).id(command.id)
                        }
                    }
                    .padding(8)
                }
                .frame(height: min(420, CGFloat(palette.found.count) * 38 + 16))
                .onChange(of: palette.chosen?.id) { _, chosen in
                    if let chosen { scroll.scrollTo(chosen) }
                }
            }
        }
    }

    private func row(_ command: Command, chosen: Bool) -> some View {
        Button {
            model.run(command)
        } label: {
            HStack {
                Text(command.title)
                Spacer()
                Text(command.key).font(.system(size: 12, design: .monospaced)).foregroundStyle(Theme.faint)
            }
            .font(.system(size: 14))
            .padding(.horizontal, 12)
            .frame(height: 36)
            .background(chosen ? Theme.selected.opacity(0.18) : .clear, in: RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(chosen ? Theme.selected : .clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(chosen ? "Do this now (Return)" : "Do this now. Or choose it with ↑ and ↓ and press Return.")
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }
}
