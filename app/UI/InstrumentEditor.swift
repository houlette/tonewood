import SwiftUI
import TonewoodShell

/// Turns the panel below the timeline from takes to the instrument and back.
struct EditorChoice: View {
    var model: AppModel

    var body: some View {
        HStack(spacing: 4) {
            button("Takes", .takes, help: "Show what was recorded for \(model.part.name)")
            button("Instrument", .instrument, help: "Choose and adjust what plays the notes of \(model.part.name)")
        }
        .padding(.leading, 8)
    }

    private func button(_ title: String, _ editor: AppModel.Editor, help: String) -> some View {
        Button(title) { model.askedEditor = editor }
            .buttonStyle(ShellButtonStyle(selected: model.editor == editor))
            .help(help)
            .accessibilityAddTraits(model.editor == editor ? .isSelected : [])
    }
}

/// Which instrument plays the part.
struct InstrumentChoice: View {
    var model: AppModel

    var body: some View {
        if model.song != nil {
            HStack(spacing: 4) {
                Text("Played by").font(.system(size: 12)).foregroundStyle(Theme.faint).padding(.trailing, 4)
                button("None", nil, help: "Take the instrument off \(model.part.name). Its notes stay, and are silent.")
                ForEach(InstrumentKind.allCases) { button($0.title, $0, help: $0.help) }
            }
            .fixedSize()
        }
    }

    private func button(_ title: String, _ kind: InstrumentKind?, help: String) -> some View {
        let chosen = model.instrument?.kind == kind?.rawValue
        return Button(title) { model.choose(instrument: kind) }
            .buttonStyle(ShellButtonStyle(selected: chosen))
            .help(help)
            .accessibilityLabel("\(model.part.name) played by: \(title)")
            .accessibilityAddTraits(chosen ? .isSelected : [])
    }
}

/// The controls of the part's instrument.
struct InstrumentEditor: View {
    var model: AppModel

    var body: some View {
        if let instrument = model.instrument {
            if let kind = instrument.known {
                controls(of: instrument, kind)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 5)
                    // Another part's are other controls, not these moved.
                    .id("\(model.part.id) \(kind)")
                    .onDisappear { model.holdLevel(false) }
            } else {
                NotBuiltYet(
                    text: "\(model.part.name) has an instrument that can't be adjusted here: \(instrument.kind). "
                        + "Choosing another replaces it, and Undo brings it back.")
            }
        } else {
            NotBuiltYet(text: nothingChosen)
        }
    }

    private var nothingChosen: String {
        guard model.song != nil else { return "Open a song to choose what plays its parts." }
        return model.part.isForKeys
            ? "No instrument is chosen. Until you choose one, a MIDI keyboard plays an electric piano here."
            : "No instrument is chosen. Choose one to play \(model.part.name) from a MIDI keyboard."
    }

    @ViewBuilder private func controls(of instrument: Song.Instrument, _ kind: InstrumentKind) -> some View {
        HStack(alignment: .top, spacing: 20) {
            if kind == .organ {
                Drawbars(model: model, instrument: instrument)
                Theme.border.frame(width: 1)
            }
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 4) {
                    switch kind {
                    case .organ:
                        label("Speaker")
                        ForEach(OrganSpeaker.allCases) { speaker in
                            choice(
                                speaker.title, on: instrument.speaker == speaker, "Organ speaker", help: speaker.help
                            ) { model.set(speaker: speaker) }
                        }
                        label("Vibrato").padding(.leading, 14)
                        vibrato(instrument.vibrato ?? .off)
                    case .electricPiano:
                        label("Struck")
                        ForEach(PianoModel.allCases) { piano in
                            choice(piano.title, on: instrument.pianoModel == piano, "Electric piano", help: piano.help) {
                                model.set(pianoModel: piano)
                            }
                        }
                    case .synth:
                        label("Start from")
                        ForEach(SynthPreset.allCases) { preset in
                            choice(preset.title, on: false, "Start from", help: preset.help) {
                                model.start(from: preset)
                            }
                        }
                    }
                }
                if kind == .organ { percussion(of: instrument) }
                sliders(instrument.controls)
            }
        }
    }

    private func vibrato(_ now: OrganVibrato) -> some View {
        Menu("\(now.title) ▾") {
            ForEach(OrganVibrato.allCases) { vibrato in
                Toggle(vibrato.description, isOn: Binding { vibrato == now } set: { _ in model.set(vibrato: vibrato) })
            }
        }
        .menuStyle(.button)
        .buttonStyle(ShellButtonStyle(selected: now != .off))
        .menuIndicator(.hidden)
        .fixedSize()
        .help("Make the pitch waver before it reaches the speaker: V is vibrato, C mixes in the steady sound as a chorus, and 3 is deepest")
        .accessibilityLabel("Organ vibrato: \(now.description)")
    }

    private func percussion(of instrument: Song.Instrument) -> some View {
        let another = instrument.canHavePercussion ? nil : "Only the upper manual has percussion, and this part plays another"
        let off = instrument.percussion == .off ? "Choose 2nd or 3rd first: the percussion is off" : nil
        return HStack(spacing: 4) {
            label("Percussion")
            ForEach(OrganPercussion.allCases) { percussion in
                choice(
                    percussion.title, on: instrument.percussion == percussion, "Organ percussion",
                    help: another ?? percussion.help
                ) { model.set(percussion: percussion) }
            }
            HStack(spacing: 4) {
                ForEach(PercussionTouch.allCases) { touch in
                    let on = instrument.has(touch)
                    choice(touch.title, on: on, "Organ percussion", help: another ?? off ?? touch.help) {
                        model.set(touch, !on)
                    }
                }
            }
            .disabled(off != nil)
            .padding(.leading, 10)
        }
        .disabled(another != nil)
    }

    private func label(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 12))
            .foregroundStyle(Theme.secondary)
            .padding(.trailing, 6)
            .accessibilityHidden(true)
    }

    private func choice(
        _ title: String, on: Bool, _ what: String, help: String, _ choose: @escaping () -> Void
    ) -> some View {
        Button(title, action: choose)
            .buttonStyle(ShellButtonStyle(selected: on))
            .help(help)
            .accessibilityLabel("\(what): \(title)")
            .accessibilityAddTraits(on ? .isSelected : [])
    }

    /// In rows of three.
    private func sliders(_ controls: [InstrumentControl]) -> some View {
        Grid(horizontalSpacing: 18, verticalSpacing: 3) {
            ForEach(0..<(controls.count + 2) / 3, id: \.self) { row in
                GridRow {
                    ForEach(0..<3, id: \.self) { column in
                        if controls.indices.contains(3 * row + column) {
                            slider(controls[3 * row + column])
                        } else {
                            Color.clear.frame(height: 1).accessibilityHidden(true)
                        }
                    }
                }
            }
        }
    }

    private func slider(_ control: InstrumentControl) -> some View {
        VStack(alignment: .leading, spacing: 0) {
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
    }

    /// A song can hold values that the slider does not reach.
    private func value(of control: InstrumentControl) -> Binding<Double> {
        Binding {
            min(max(control.value, control.range.lowerBound), control.range.upperBound)
        } set: {
            model.moveInstrument(control.id, to: $0)
        }
    }
}

/// The organ's drawbars: the further down one is pulled, the louder its pipe.
private struct Drawbars: View {
    var model: AppModel
    var instrument: Song.Instrument
    @FocusState private var focus: Drawbar.ID?

    private static let width = 22.0

    var body: some View {
        HStack(spacing: 10) {
            ForEach(instrument.drawbars) { bar in
                VStack(spacing: 2) {
                    GeometryReader { space in track(of: bar, height: Double(space.size.height)) }
                        .frame(width: Self.width)
                    Text(bar.feet)
                        .font(.system(size: 12, design: .monospaced))
                        .foregroundStyle(Theme.faint)
                        .lineLimit(1)
                        .fixedSize()
                        .accessibilityHidden(true)
                }
                .frame(width: 34)
                .opacity(instrument.isSilenced(bar) ? 0.45 : 1)
            }
        }
    }

    private func track(of bar: Drawbar, height: Double) -> some View {
        let shape = RoundedRectangle(cornerRadius: 4)
        // One that is pushed in still shows its end.
        let length = max(0.05, Double(bar.value) / 8) * (height - 4)
        return shape.fill(Theme.deep)
            .overlay(alignment: .top) {
                RoundedRectangle(cornerRadius: 2)
                    .fill(Theme.lit)
                    .frame(height: max(0, length))
                    .padding(2)
            }
            .overlay(shape.strokeBorder(focus == bar.id ? Theme.selected : Theme.border, lineWidth: focus == bar.id ? 2 : 1))
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { drag in
                        focus = bar.id
                        model.holdLevel(true)
                        model.pull(drawbar: bar.id, to: Int((Double(drag.location.y) / max(1, height) * 8).rounded()))
                    }
                    .onEnded { _ in model.holdLevel(false) }
            )
            .focusable(interactions: .edit)
            .focusEffectDisabled()
            .focused($focus, equals: bar.id)
            .onKeyPress(keys: [.upArrow, .downArrow, .leftArrow, .rightArrow]) { press in
                guard press.modifiers.isDisjoint(with: [.command, .option, .control]) else { return .ignored }
                let more = press.key == .upArrow || press.key == .rightArrow
                model.pull(drawbar: bar.id, to: bar.value + (more ? 1 : -1))
                return .handled
            }
            .help(
                instrument.isSilenced(bar)
                    ? "The \(bar.feet) drawbar, at \(bar.value) of 8. It is silent while the percussion is on, as on a Hammond."
                    : "The \(bar.feet) drawbar, at \(bar.value) of 8. Pull it down for more of that pitch, or press ↑ for more and ↓ for less."
            )
            .accessibilityElement()
            .accessibilityLabel("Drawbar \(bar.feet)")
            .accessibilityValue("\(bar.value) of 8" + (instrument.isSilenced(bar) ? ", silent while the percussion is on" : ""))
            .accessibilityAdjustableAction { direction in
                switch direction {
                case .increment: model.pull(drawbar: bar.id, to: bar.value + 1)
                case .decrement: model.pull(drawbar: bar.id, to: bar.value - 1)
                @unknown default: break
                }
            }
    }
}
