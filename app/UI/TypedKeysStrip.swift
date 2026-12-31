import SwiftUI
import TonewoodShell

/// Below every lens while the Mac's own keyboard plays: which key is which note.
struct TypedKeysStrip: View {
    var model: AppModel
    var keys: TypedKeys

    static let height: CGFloat = 92

    var body: some View {
        HStack(spacing: 20) {
            about.frame(maxWidth: .infinity, alignment: .leading)
            TypedKeysPicture(keys: keys)
                .help("Play these with the letters on your Mac's keyboard. Hold Tab to sustain.")
            controls.frame(maxWidth: .infinity, alignment: .trailing)
        }
        .font(.system(size: 13))
        .lineLimit(1)
        .padding(.horizontal, 12)
        .frame(height: Self.height)
        .background(Theme.base)
        .overlay(alignment: .top) { Theme.border.frame(height: 1) }
    }

    private var about: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Playing \(model.part.name)").fontWeight(.semibold)
            if let problem = model.typedKeysProblem {
                Text("▲ \(problem.text)").foregroundStyle(Theme.amber)
                if let other = problem.otherPart {
                    Button("Play \(other.name)") { model.playInstrument() }
                        .buttonStyle(ShellButtonStyle())
                        .help("Select \(other.name), which has something to play")
                } else if !model.isReady {
                    Button("Set up…") { model.setUp() }
                        .buttonStyle(ShellButtonStyle())
                        .help("Choose your interface, or your Mac's own speakers")
                }
            } else {
                Text(keys.sustains ? "Sustaining" : "Hold Tab to sustain").foregroundStyle(Theme.faint)
            }
        }
    }

    private var controls: some View {
        HStack(spacing: 14) {
            VStack(spacing: 6) {
                stepper(
                    "Octave", "C\(keys.octave)",
                    down: ("An octave lower (Z)", keys.canGoLower, "This is the lowest octave", { model.lowerTypedKeys() }),
                    up: ("An octave higher (X)", keys.canGoHigher, "This is the highest octave", { model.raiseTypedKeys() }))
                stepper(
                    "Touch", "\(keys.velocity)",
                    down: ("Play softer (C)", keys.canBeSofter, "This is the softest", { model.softenTypedKeys() }),
                    up: ("Play harder (V)", keys.canBeHarder, "This is the hardest", { model.hardenTypedKeys() }))
            }
            Button("Done") { model.toggleTypedKeys() }
                .buttonStyle(ShellButtonStyle())
                .help("Stop playing with the Mac's keyboard (⇧⌘K)")
        }
        .fixedSize()
    }

    private typealias Step = (help: String, isOn: Bool, whyNot: String, act: @MainActor () -> Void)

    private func stepper(_ name: String, _ value: String, down: Step, up: Step) -> some View {
        HStack(spacing: 6) {
            Text(name).foregroundStyle(Theme.secondary).frame(width: 46, alignment: .leading)
            button("−", down)
            Text(value).monospacedDigit().frame(width: 30)
            button("+", up)
        }
    }

    private func button(_ sign: String, _ step: Step) -> some View {
        Button(sign) { step.act() }
            .buttonStyle(ShellButtonStyle())
            .disabled(!step.isOn)
            .help(step.isOn ? step.help : step.whyNot)
            .accessibilityLabel(step.help)
    }
}

private struct TypedKeysPicture: View {
    var keys: TypedKeys

    private static let white = CGSize(width: 34, height: 74)
    private static let black = CGSize(width: 22, height: 44)
    private static let whites = TypedKeys.keys.filter { !$0.isBlack }

    var body: some View {
        ZStack(alignment: .topLeading) {
            HStack(spacing: 0) {
                ForEach(Self.whites) { key in
                    face(key, Self.white, keys.isDown(key) ? Theme.selected : Theme.lit, Theme.deep)
                }
            }
            ForEach(TypedKeys.keys.filter(\.isBlack)) { key in
                let before = Self.whites.filter { $0.step < key.step }.count
                face(key, Self.black, keys.isDown(key) ? Theme.selected : Theme.deep, keys.isDown(key) ? Theme.deep : Theme.text)
                    .offset(x: CGFloat(before) * Self.white.width - Self.black.width / 2)
            }
        }
        .fixedSize()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Piano keys from A, which is C\(keys.octave), to the apostrophe")
    }

    private func face(_ key: TypedKeys.Key, _ size: CGSize, _ fill: Color, _ text: Color) -> some View {
        Text(key.label)
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(text)
            .padding(.bottom, 6)
            .frame(width: size.width, height: size.height, alignment: .bottom)
            .background(fill, in: RoundedRectangle(cornerRadius: 3))
            .overlay(RoundedRectangle(cornerRadius: 3).strokeBorder(Theme.border))
    }
}
