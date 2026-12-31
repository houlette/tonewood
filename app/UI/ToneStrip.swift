import SwiftUI
import TonewoodShell

/// Always at the bottom of Sculpt; folds to one line.
struct ToneStrip: View {
    @Bindable var model: AppModel

    /// The whole strip's, so that picking another part moves nothing.
    private static let height = 96.0

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Text("Tone").font(.system(size: 13, weight: .semibold))
                Chip(text: model.part.name)
                if model.toneFolded {
                    Text(model.toneSummary)
                        .font(.system(size: 12))
                        .foregroundStyle(Theme.secondary)
                        .lineLimit(1)
                }
                Spacer()
                Button(model.toneFolded ? "▴ Unfold" : "▾ Fold") { model.toneFolded.toggle() }
                    .buttonStyle(ShellButtonStyle())
                    .help(
                        model.toneFolded
                            ? "Show the sliders that shape how \(model.part.name) sounds"
                            : "Fold the sliders away, for more room above")
            }
            .padding(.horizontal, 12)
            .frame(height: 44)
            if !model.toneFolded {
                controls.frame(height: Self.height).padding(.horizontal, 12).padding(.bottom, 10)
            }
        }
        .background(Theme.surface)
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Theme.border))
    }

    @ViewBuilder private var controls: some View {
        let tone = model.tone
        if tone.isEmpty {
            NotBuiltYet(text: "Open a song to shape how its parts sound.")
        } else {
            let goals = tone.filter { !$0.isRoom }
            HStack(alignment: .top, spacing: 16) {
                TonePicture(model: model)
                VStack(spacing: 8) {
                    ForEach(0..<(goals.count + 1) / 2, id: \.self) { row in
                        HStack(spacing: 14) {
                            ForEach(goals[(2 * row)..<min(2 * row + 2, goals.count)]) { slider($0) }
                        }
                    }
                }
                Theme.border.frame(width: 1)
                VStack(spacing: 8) {
                    ForEach(tone.filter(\.isRoom)) { slider($0) }
                }
                .frame(maxWidth: 260)
            }
        }
    }

    private func slider(_ control: ToneControl) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                Text(control.name).lineLimit(1)
                Spacer(minLength: 0)
                Text(control.text).monospacedDigit().foregroundStyle(Theme.text).fixedSize()
            }
            .font(.system(size: 12))
            .foregroundStyle(Theme.secondary)
            .accessibilityHidden(true)
            Slider(value: value(of: control), in: control.range, onEditingChanged: { model.holdLevel($0) })
                .controlSize(.small)
                .accessibilityLabel("\(model.part.name): \(control.name)")
                .accessibilityValue(control.text)
        }
        .frame(maxWidth: .infinity)
        .help(control.help)
        .contextMenu {
            if let target = ControlTarget(goal: control.id) {
                Button("Turn a Knob to Control This") { model.learn(target) }
                if model.controls.isLearned(target) {
                    Button("Forget Its Knob") { model.forgetControl(target) }
                }
            }
        }
        // Another part's is another slider, not this one moved.
        .id("\(model.part.id) \(control.id)")
    }

    /// A song can hold values that the slider does not reach.
    private func value(of control: ToneControl) -> Binding<Double> {
        Binding {
            min(max(control.value, control.range.lowerBound), control.range.upperBound)
        } set: {
            model.moveTone(control.id, to: $0)
        }
    }
}

extension ToneControl {
    fileprivate var isRoom: Bool {
        if case .room = id { true } else { false }
    }
}

/// What the part's EQ does, from low notes to high.
private struct TonePicture: View {
    var model: AppModel

    private static let points = 160

    var body: some View {
        let (curve, tint) = (model.toneCurve(count: Self.points), model.part.tint)
        VStack(spacing: 2) {
            Canvas { context, size in
                let y = { (db: Double) -> CGFloat in
                    size.height / 2 * CGFloat(1 - min(max(db / ToneCurve.most, -1), 1))
                }
                for db in [-6.0, 0, 6] {
                    var line = Path()
                    line.move(to: CGPoint(x: 0, y: y(db)))
                    line.addLine(to: CGPoint(x: size.width, y: y(db)))
                    context.stroke(line, with: .color(Theme.border.opacity(db == 0 ? 1 : 0.5)), lineWidth: 1)
                }
                guard curve.count > 1 else { return }
                var path = Path()
                for (index, db) in curve.enumerated() {
                    let x = size.width * CGFloat(index) / CGFloat(curve.count - 1)
                    let point = CGPoint(x: x, y: y(db))
                    if index == 0 { path.move(to: point) } else { path.addLine(to: point) }
                }
                context.stroke(path, with: .color(tint), lineWidth: 2)
            }
            .background(Theme.deep)
            .clipShape(RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Theme.border))
            HStack {
                Text("Low")
                Spacer()
                Text("What this part's EQ does")
                Spacer()
                Text("High")
            }
            .font(.system(size: 12))
            .foregroundStyle(Theme.faint)
            .lineLimit(1)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Picture of what the EQ of \(model.part.name) does. The sliders beside it say the same.")
    }
}
