import SwiftUI
import TonewoodShell

struct HeadphonesView: View {
    var model: AppModel
    var dismiss: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Headphones").fontWeight(.semibold)
                Spacer()
                if model.isReady { Chip(text: model.speakerState) }
            }
            if model.isReady && !model.hasHeadphones {
                Text("Tonewood doesn't know which output your headphones are on, so they stay silent.")
                    .foregroundStyle(Theme.amber)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Text("Band")
                Slider(value: Binding { model.balance } set: { model.setBalance($0) })
                    .accessibilityLabel("Balance: more band or more me")
                Text("Me")
            }
            Toggle("Headphone reverb", isOn: Binding { model.reverb } set: { model.setReverb($0) })
            Text("Only you hear it. It is never recorded.").foregroundStyle(Theme.faint)
            Picker("Before a section", selection: Binding { model.sectionCues } set: { model.setSectionCues($0) }) {
                Text("Nothing").tag(SectionCues.none)
                Text("Chime").tag(SectionCues.chime)
                Text("Say its name").tag(SectionCues.voice)
            }
            Text("In the bar before it starts. The speakers and your recordings stay free of it.")
                .foregroundStyle(Theme.faint)
                .fixedSize(horizontal: false, vertical: true)
            Button("Set up inputs and outputs…") {
                dismiss()
                model.setUp()
            }
            .buttonStyle(ShellButtonStyle())
        }
        .font(.system(size: 13))
        .padding(16)
        .frame(width: 320)
    }
}

/// Chooses the part a take goes on and the input it comes from.
struct RecordView: View {
    @Bindable var model: AppModel
    private static let lastBar = 9_999

    private var explanation: String {
        guard let bars = model.stretchName else {
            return "The take starts at the bar the playhead is in, after counting one bar in."
        }
        if model.repeats {
            return
                "You play along before \(bars), which then repeat until you stop. Each pass is a take of its own, and the last whole one is heard."
        }
        return "You play along before and after \(bars), and only \(bars) will change. It stops by itself."
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Record").fontWeight(.semibold)
            Picker("Part", selection: $model.selectedPart) {
                ForEach(model.parts) { Text($0.name).tag($0.id) }
            }
            if model.device == nil {
                Text("Connect your interface to choose an input.").foregroundStyle(Theme.faint)
            } else if model.hasNoInputs {
                Text("Choose a microphone under Set up inputs and outputs. Without one, only notes can be kept.")
                    .foregroundStyle(Theme.faint)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                Picker("From", selection: Binding { model.recordInputs } set: { model.setRecordInputs($0) }) {
                    ForEach(model.recordChoices, id: \.self) { Text(model.describe(inputs: $0)).tag($0) }
                }
                .disabled(model.reopening)
            }
            Toggle(
                "Only some bars",
                isOn: Binding {
                    model.stretch != nil
                } set: { only in
                    if only {
                        model.choose(bars: model.position.bar, to: model.position.bar)
                    } else {
                        model.forgetBars()
                    }
                }
            )
            .disabled(model.song == nil)
            if let bars = model.stretch {
                Stepper(
                    "From bar \(bars.lowerBound)",
                    value: Binding { bars.lowerBound } set: { model.choose(bars: $0, to: max($0, bars.upperBound)) },
                    in: 1...Self.lastBar)
                Stepper(
                    "To bar \(bars.upperBound)",
                    value: Binding { bars.upperBound } set: { model.choose(bars: min(bars.lowerBound, $0), to: $0) },
                    in: 1...Self.lastBar)
                Toggle(
                    "Repeat until I stop", isOn: Binding { model.repeats } set: { model.setRepeats($0) })
                Picker("Play along for", selection: Binding { model.runUp } set: { model.setRunUp($0) }) {
                    ForEach(AppModel.runUps, id: \.self) { Text($0 == 1 ? "1 bar" : "\($0) bars").tag($0) }
                }
            }
            Text(explanation)
                .foregroundStyle(Theme.faint)
                .fixedSize(horizontal: false, vertical: true)
        }
        .font(.system(size: 13))
        .padding(16)
        .frame(width: 320)
    }
}

/// Chooses the interface and says what is plugged into it.
struct SetupView: View {
    @Bindable var model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Set up inputs and outputs").font(.system(size: 20, weight: .bold))
            devices
            if model.device != nil, model.isReady || model.reopening {
                ScrollView {
                    VStack(alignment: .leading, spacing: 20) {
                        HStack(alignment: .top, spacing: 24) {
                            if !model.hasNoInputs { inputs }
                            outputs
                        }
                        KeyboardControls(model: model)
                    }
                }
                .disabled(model.reopening)
            }
            Spacer(minLength: 0)
            Text(
                "Tonewood silences the speakers whenever a mic is ready to record. It can't silence sound your interface sends to them by itself, such as MOTU's CueMix."
            )
            .foregroundStyle(Theme.faint)
            .fixedSize(horizontal: false, vertical: true)
            HStack {
                if let message = model.message {
                    Text(message).foregroundStyle(Theme.amber).lineLimit(2)
                }
                Spacer()
                Button("Done") {
                    model.stopLearning()
                    model.settingUp = false
                }
                    .keyboardShortcut(.defaultAction)
            }
        }
        .font(.system(size: 13))
        .padding(24)
        .frame(width: 760, height: 600)
    }

    @ViewBuilder private var devices: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("What do you play through?").fontWeight(.semibold)
                Spacer()
                Button("Look again") { model.setUp() }
            }
            if model.devices.isEmpty {
                Text("Nothing to play through was found.").foregroundStyle(Theme.faint)
            }
            ForEach(model.devices.filter { $0.inputs == 0 || $0.outputs > 0 }) { device in
                HStack {
                    Button {
                        model.use(device)
                    } label: {
                        Label(device.name, systemImage: device == model.output ? "largecircle.fill.circle" : "circle")
                    }
                    .buttonStyle(.plain)
                    .disabled(!device.isUsable || model.reopening)
                    Spacer()
                    Text(detail(of: device)).foregroundStyle(Theme.faint)
                }
            }
            if model.output?.inputs == 0 { mic }
        }
    }

    /// For a headset, whose mic is a device of its own.
    private var mic: some View {
        HStack {
            Picker(
                "Sing into",
                selection: Binding {
                    model.mic?.uid
                } set: { uid in
                    model.use(mic: model.mics.first { $0.device.uid == uid }?.device)
                }
            ) {
                Text("Nothing").tag(String?.none)
                ForEach(model.mics, id: \.device.uid) { mic in
                    Text(mic.fits ? mic.device.name : "\(mic.device.name) (no sample rate in common)")
                        .tag(String?.some(mic.device.uid))
                }
            }
            .frame(maxWidth: 380)
            .disabled(model.reopening || model.mics.isEmpty)
            .help(
                model.mics.isEmpty
                    ? "No microphone was found. Plug in a headset that has one, then choose Look again."
                    : "The mic to record, such as your headset's. Set the outputs to Headphones to hear the song while you sing.")
            Spacer()
            if model.mic != nil, model.isReady, !model.hasHeadphones {
                Text("▲ Set your outputs to Headphones below").foregroundStyle(Theme.amber)
            }
        }
    }

    private func detail(of device: AudioDevice) -> String {
        device.isUsable
            ? device.inputs == 0
                ? "\(device.outputs) out" : "\(device.inputs) in, \(device.outputs) out"
            : device.outputs == 0 ? "Can't be used: it has no outputs" : "Can't be used at its sample rates"
    }

    /// One width for every row, so the menus line up.
    private func name(of channel: Int, input: Bool) -> some View {
        Text(model.channelName(channel, input: input))
            .lineLimit(1)
            .frame(width: 80, alignment: .leading)
            .accessibilityHidden(true)
    }

    private var inputs: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("What's plugged into each input?").fontWeight(.semibold)
            ForEach(0..<(model.device?.inputs ?? 0), id: \.self) { channel in
                HStack {
                    name(of: channel, input: true)
                    Picker(
                        model.channelName(channel, input: true),
                        selection: Binding {
                            model.inputKind(channel)
                        } set: {
                            model.setUse(.input($0), channel: channel)
                        }
                    ) {
                        ForEach(InputKind.allCases, id: \.self) { Text($0.title) }
                    }
                    .labelsHidden()
                    Toggle(
                        "Hear it",
                        isOn: Binding {
                            model.heard.contains(channel)
                        } set: {
                            model.setHeard($0, input: channel)
                        })
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var outputs: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Where does each output go?").fontWeight(.semibold)
            ForEach(0..<(model.device?.outputs ?? 0), id: \.self) { channel in
                HStack {
                    name(of: channel, input: false)
                    Picker(
                        model.channelName(channel, input: false),
                        selection: Binding {
                            model.outputRole(channel)
                        } set: {
                            model.setUse(.output($0), channel: channel)
                        }
                    ) {
                        ForEach(OutputRole.allCases, id: \.self) { Text($0.title) }
                    }
                    .labelsHidden()
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
