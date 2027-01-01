import SwiftUI
import TonewoodShell

/// A lane's name, with its blend and its menu while they are of use. Where it
/// is heard shows otherwise.
struct LaneHeader: View {
    var lane: PartLane
    var part: BandPart
    var model: AppModel
    @State private var hovered = false
    @State private var typed = ""
    @FocusState private var focus: Control?

    private enum Control { case name, share, menu }

    private var isRenaming: Bool { model.renamingLane == lane.id }
    private var showsControls: Bool { hovered || focus == .share || focus == .menu }
    /// One slider below blends the two.
    private var isPaired: Bool { model.pair(in: part) != nil }

    var body: some View {
        HStack(spacing: 6) {
            if isRenaming {
                TextField("Name", text: $typed)
                    .textFieldStyle(.roundedBorder)
                    .controlSize(.small)
                    .focused($focus, equals: .name)
                    .onSubmit(take)
                    .onExitCommand { model.renamingLane = nil }
                    .onChange(of: focus) { old, new in if old == .name, new != .name { take() } }
                    .onAppear { (typed, focus) = (lane.name, .name) }
                    .help("What this lane is called. Press Return to change it, or Esc to leave it.")
            } else {
                Button {
                    model.selectedPart = part.id
                } label: {
                    Text(lane.name)
                        .lineLimit(1)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .foregroundStyle(Theme.secondary)
                .help("\(lane.name), a lane of \(part.name). \(place). Click to select \(part.name).")
                .accessibilityLabel("\(lane.name), a lane of \(part.name), \(place)")
                // Only unseen, so that the keyboard and VoiceOver get to them.
                controls
                    .opacity(showsControls ? 1 : 0)
                    .overlay(alignment: .trailing) {
                        Text(isPaired ? "" : lane.share == 100 ? lane.placeText : "\(lane.placeText) · \(lane.shareText)")
                            .foregroundStyle(Theme.faint)
                            .fixedSize()
                            .opacity(showsControls ? 0 : 1)
                            .allowsHitTesting(false)
                            .accessibilityHidden(true)
                    }
            }
        }
        .font(.system(size: 12))
        .padding(.leading, 28)
        .padding(.trailing, 8)
        .frame(maxHeight: .infinity)
        .laneBackground()
        .onHover { hovered = $0 }
    }

    private var place: String {
        lane.pan == 0 ? "In the middle" : lane.placeText
    }

    private var controls: some View {
        HStack(spacing: 5) {
            if !isPaired {
                Slider(value: share, in: PartLane.shares, onEditingChanged: { model.holdLevel($0) })
                    .controlSize(.mini)
                    .frame(width: 64)
                    .focused($focus, equals: .share)
                    .disabled(model.recording != .off)
                    .help(model.unlessRecording("How much of \(lane.name) is in \(part.name). 100% is as recorded."))
                    .accessibilityLabel("\(lane.name) blend")
                    .accessibilityValue(lane.shareText)
                Text(lane.shareText)
                    .monospacedDigit()
                    .foregroundStyle(Theme.secondary)
                    .frame(width: 34, alignment: .trailing)
                    .accessibilityHidden(true)
            }
            Menu("⋯") {
                Button("Rename \(lane.name)…") { model.renamingLane = lane.id }
                Picker("Voice of \(lane.name)", selection: voice) {
                    Text("No Voice").tag(Voice?.none)
                    ForEach(Voice.allCases) { Text($0.title).tag(Optional($0)) }
                }
                Divider()
                Button(
                    lane.isEmpty ? "Remove \(lane.name)" : "Remove \(lane.name) and Keep Its Recordings in \(part.name)"
                ) { model.remove(lane) }
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .frame(width: 22)
            .focused($focus, equals: .menu)
            .disabled(model.recording != .off)
            .help(model.unlessRecording("Rename \(lane.name), say which voice it is, or remove it"))
            .accessibilityLabel("Change \(lane.name)")
        }
    }

    private func take() {
        guard isRenaming else { return }
        model.renamingLane = nil
        model.rename(lane, to: typed)
    }

    private var share: Binding<Double> {
        Binding {
            min(max(lane.share, PartLane.shares.lowerBound), PartLane.shares.upperBound)
        } set: {
            model.moveShare(of: lane, to: $0)
        }
    }

    private var voice: Binding<Voice?> {
        Binding { lane.voice } set: { model.setVoice($0, of: lane) }
    }
}

/// Beside what is in a part but in none of its lanes.
struct LooseHeader: View {
    var part: BandPart

    var body: some View {
        Text("In no lane")
            .font(.system(size: 12))
            .italic()
            .foregroundStyle(Theme.faint)
            .padding(.leading, 28)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
            .laneBackground()
            .accessibilityLabel("Recordings of \(part.name) in no lane")
    }
}

/// Adds a lane to a part.
struct LaneAdder: View {
    var part: BandPart
    var model: AppModel

    var body: some View {
        Menu("+ Add a lane") {
            ForEach(model.laneIdeas(for: part), id: \.name) { idea in
                Button("Add \(idea.name)") { model.addLane(idea.name, voice: idea.voice, to: part) }
            }
            Divider()
            Button("Add Another Lane") { model.addLane("Lane", to: part) }
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .font(.system(size: 12))
        .disabled(model.recording != .off)
        .help(
            model.unlessRecording(
                "Add a lane to \(part.name), for another voice or microphone. Then right-click a recording to move it there."))
        .accessibilityLabel("Add a lane to \(part.name)")
        .padding(.leading, 24)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
        .laneBackground()
    }
}

/// One slider from the first to the second of two microphones.
struct PairBlend: View {
    var part: BandPart
    var model: AppModel

    var body: some View {
        if let (one, other) = model.pair(in: part) {
            let value = model.balance(of: part)
            HStack(spacing: 8) {
                Text(one.name).lineLimit(1)
                Slider(
                    value: Binding { value } set: { model.moveBalance(of: part, to: $0) }, in: 0...100,
                    onEditingChanged: { model.holdLevel($0) }
                )
                .controlSize(.mini)
                .frame(width: 180)
                .disabled(model.recording != .off)
                .help(model.unlessRecording("Blend \(one.name) and \(other.name). More \(other.name) to the right."))
                .accessibilityLabel("Blend of \(one.name) and \(other.name)")
                .accessibilityValue("\(Int(value.rounded()))% \(other.name)")
                Text(other.name).lineLimit(1)
                Text("\(Int((100 - value).rounded())) : \(Int(value.rounded()))")
                    .monospacedDigit()
                    .foregroundStyle(Theme.faint)
                    .accessibilityHidden(true)
            }
            .font(.system(size: 12))
            .foregroundStyle(Theme.secondary)
            .padding(.horizontal, 12)
            .frame(maxHeight: .infinity)
        }
    }
}

extension View {
    fileprivate func laneBackground() -> some View {
        background(Theme.deep.opacity(0.5))
            .overlay(alignment: .bottom) { Theme.border.opacity(0.6).frame(height: 1) }
    }
}
