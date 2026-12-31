import SwiftUI
import TonewoodShell

/// What the buttons and knobs of a MIDI keyboard do, and teaching them.
struct KeyboardControls: View {
    var model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("What do your keyboard's buttons and knobs do?").fontWeight(.semibold)
            Text("Press Teach, then the button or knob. Knobs change the part you have selected.")
                .foregroundStyle(Theme.faint)
            HStack(alignment: .top, spacing: 24) {
                list(ControlTarget.buttons)
                list(ControlTarget.knobs)
            }
        }
    }

    private func list(_ targets: [ControlTarget]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(targets) { target in
                HStack {
                    VStack(alignment: .leading, spacing: 1) {
                        Text(target.title)
                        Text(model.controls.source(of: target)).font(.system(size: 12)).foregroundStyle(Theme.faint)
                    }
                    .lineLimit(1)
                    Spacer(minLength: 0)
                    if model.controls.isLearned(target) {
                        Button("Forget") { model.forgetControl(target) }
                            .help("Forget the \(target.isKnob ? "knob" : "button") you taught for “\(target.title)”")
                            .accessibilityLabel("Forget what is taught for \(target.title)")
                    }
                    if model.learning == target {
                        Button("Waiting…") { model.stopLearning() }
                            .help("Stop waiting for a \(target.isKnob ? "knob" : "button") to be used")
                    } else {
                        Button("Teach") { model.learn(target) }
                            .help(
                                "Click, then \(target.isKnob ? "turn the knob" : "press the button") on your keyboard that should do this"
                            )
                            .accessibilityLabel("Teach \(target.title)")
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
