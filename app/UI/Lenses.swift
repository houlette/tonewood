import SwiftUI
import TonewoodShell

struct WriteView: View {
    var body: some View {
        Panel(title: "Song sheet") {
        } content: {
            NotBuiltYet(text: "Sections, chords and words will be here. The app can't open or save songs yet.")
        }
        .padding(12)
    }
}

struct StageView: View {
    var body: some View {
        HStack(spacing: 12) {
            Panel(title: "Stage") {
            } content: {
                NotBuiltYet(text: "You will place each part left to right and front to back here.")
            }
            Panel(title: "Levels") {
            } content: {
                NotBuiltYet(text: "Each part's level will be here, once the app can open songs.")
            }
        }
        .padding(12)
    }
}

/// Read from eight feet away: nothing here is smaller than 56 points.
struct TrackView: View {
    var model: AppModel

    var body: some View {
        HStack(spacing: 24) {
            LevelBar(level: model.level)
            VStack(alignment: .leading) {
                Text(model.playing ? "Playing" : model.isReady ? "Ready" : "Not connected")
                    .font(.system(size: 72, weight: .bold))
                Spacer()
                Text(model.position.description)
                    .font(.system(size: 220, weight: .bold))
                    .monospacedDigit()
                Spacer()
                HStack(spacing: 48) {
                    Text(verdict)
                        .foregroundStyle(warns ? Theme.amber : Theme.text)
                    Spacer()
                    if model.isReady {
                        Text(model.speakersMuted ? "Speakers off" : "Speakers on")
                    }
                }
                .font(.system(size: 56, weight: .semibold))
            }
            .lineLimit(1)
            .minimumScaleFactor(0.5)
            .frame(maxWidth: .infinity, alignment: .leading)
            LevelBar(level: model.level)
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 24)
        .background(Color(hex: 0x0D0B09))
    }

    private var warns: Bool { model.level.verdict == .tooLoud }

    private var verdict: String {
        (warns ? "▲ " : "") + (model.isReady ? model.level.verdict.title : "No signal")
    }
}

/// The loudest input. The words beside it say the same.
private struct LevelBar: View {
    var level: InputLevel

    var body: some View {
        VStack(spacing: 4) {
            ForEach((0..<InputLevel.segments).reversed(), id: \.self) { segment in
                RoundedRectangle(cornerRadius: 3)
                    .fill(
                        segment >= level.lit
                            ? Theme.elevated.opacity(0.6)
                            : level.verdict == .tooLoud ? Theme.amber : Theme.lit)
            }
        }
        .frame(width: 24)
        .frame(maxHeight: 520)
        .accessibilityHidden(true)
    }
}

struct SculptView: View {
    @Bindable var model: AppModel

    private static let headerWidth = 270.0

    var body: some View {
        VStack(spacing: 12) {
            timeline.frame(minHeight: 260).layoutPriority(1)
            Panel(title: model.selectedPart.name) {
            } content: {
                NotBuiltYet(text: "Nothing is recorded for \(model.selectedPart.name) yet. Its editor will be here.")
            }
            .frame(minHeight: 110, maxHeight: 230)
            ToneStrip(model: model)
        }
        .padding(12)
    }

    private var timeline: some View {
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                Text("Band parts")
                    .padding(.leading, 12)
                    .frame(width: Self.headerWidth, alignment: .leading)
                ForEach(0..<Timeline.barsPerPage, id: \.self) { bar in
                    Text("\(model.firstBar + bar + 1)")
                        .padding(.leading, 6)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .font(.system(size: 12, design: .monospaced))
            .foregroundStyle(Theme.faint)
            .frame(height: 24)
            Theme.border.frame(height: 1)
            HStack(spacing: 0) {
                VStack(spacing: 0) {
                    ForEach(BandPart.allCases) { part in
                        PartHeader(part: part, selected: model.selectedPart == part) {
                            model.selectedPart = part
                        }
                    }
                }
                .frame(width: Self.headerWidth)
                TimelineCanvas(model: model)
            }
        }
        .background(Theme.surface)
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Theme.border))
    }
}

private struct PartHeader: View {
    var part: BandPart
    var selected: Bool
    var select: () -> Void

    var body: some View {
        Button(action: select) {
            HStack(spacing: 6) {
                Circle().fill(part.tint).frame(width: 9, height: 9)
                Text(part.name).font(.system(size: 13, weight: .semibold))
                Spacer()
            }
            .padding(.leading, 13)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(selected ? Theme.selected.opacity(0.12) : .clear)
            .overlay(alignment: .leading) {
                (selected ? Theme.selected : .clear).frame(width: 3)
            }
            .overlay(alignment: .bottom) { Theme.border.opacity(0.6).frame(height: 1) }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// Always at the bottom of Sculpt; folds to one line.
private struct ToneStrip: View {
    @Bindable var model: AppModel

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Text("Tone").font(.system(size: 13, weight: .semibold))
                Chip(text: model.selectedPart.name)
                Spacer()
                Button(model.toneFolded ? "▴ Unfold" : "▾ Fold") { model.toneFolded.toggle() }
                    .buttonStyle(ShellButtonStyle())
            }
            .padding(.horizontal, 12)
            .frame(height: 44)
            if !model.toneFolded {
                NotBuiltYet(text: "The controls that shape a part's sound will be here.").frame(height: 90)
            }
        }
        .background(Theme.surface)
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Theme.border))
    }
}
