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
                    .help("Right for more of what you play, left for more of the band. Only in your headphones.")
                    .accessibilityLabel("Balance: more band or more me")
                Text("Me")
            }
            Toggle("Headphone reverb", isOn: Binding { model.reverb } set: { model.setReverb($0) })
                .help(model.reverb ? "Take the reverb out of your headphones" : "Add reverb in your headphones while you play")
            Text("Only you hear it. It is never recorded.").foregroundStyle(Theme.faint)
            Picker("Before a section", selection: Binding { model.sectionCues } set: { model.setSectionCues($0) }) {
                Text("Nothing").tag(SectionCues.none)
                Text("Chime").tag(SectionCues.chime)
                Text("Say its name").tag(SectionCues.voice)
            }
            .help("What tells you in your headphones that a new section is coming")
            Text("In the bar before it starts. The speakers and your recordings stay free of it.")
                .foregroundStyle(Theme.faint)
                .fixedSize(horizontal: false, vertical: true)
            Button("Set up inputs and outputs…") {
                dismiss()
                model.setUp()
            }
            .buttonStyle(ShellButtonStyle())
            .help(model.unlessRecording("Choose your interface, and say what is plugged into it"))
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
            .help("The part of the band that the next take is for")
            if model.device == nil {
                Text("Connect your interface to choose an input.").foregroundStyle(Theme.faint)
            } else {
                Picker("From", selection: Binding { model.recordInputs } set: { model.setRecordInputs($0) }) {
                    ForEach(model.recordChoices, id: \.self) { Text(model.describe(inputs: $0)).tag($0) }
                }
                .disabled(model.reopening)
                .help(model.unlessConnecting("The input the take is recorded from, or two for stereo"))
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
            .help(
                model.song == nil
                    ? "Open a song first"
                    : model.stretch == nil
                        ? "Record only the bars you choose, and keep the rest as it is"
                        : "Forget the chosen bars, and record from the playhead on")
            if let bars = model.stretch {
                Stepper(
                    "From bar \(bars.lowerBound)",
                    value: Binding { bars.lowerBound } set: { model.choose(bars: $0, to: max($0, bars.upperBound)) },
                    in: 1...Self.lastBar
                )
                .help("The first bar to record")
                Stepper(
                    "To bar \(bars.upperBound)",
                    value: Binding { bars.upperBound } set: { model.choose(bars: min(bars.lowerBound, $0), to: $0) },
                    in: 1...Self.lastBar
                )
                .help("The last bar to record")
                Toggle(
                    "Repeat until I stop", isOn: Binding { model.repeats } set: { model.setRepeats($0) }
                )
                .help(
                    model.repeats
                        ? "Record the chosen bars only once"
                        : "Record the chosen bars again and again, each time as a take of its own")
                Picker("Play along for", selection: Binding { model.runUp } set: { model.setRunUp($0) }) {
                    ForEach(AppModel.runUps, id: \.self) { Text($0 == 1 ? "1 bar" : "\($0) bars").tag($0) }
                }
                .help("How much of the song you hear before the chosen bars, to play yourself in")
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
                            inputs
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
                    .help("Go back to the song. What you set here is already saved. (Return)")
            }
        }
        .font(.system(size: 13))
        .padding(24)
        .frame(width: 760, height: 600)
    }

    @ViewBuilder private var devices: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Which box are you plugged into?").fontWeight(.semibold)
                Spacer()
                Button("Look again") { model.setUp() }
                    .help("Look for interfaces that you have just plugged in or switched on")
            }
            if model.devices.isEmpty {
                Text("No audio interface was found.").foregroundStyle(Theme.faint)
            }
            ForEach(model.devices) { device in
                HStack {
                    Button {
                        model.use(device)
                    } label: {
                        Label(device.name, systemImage: device.uid == model.deviceUID ? "largecircle.fill.circle" : "circle")
                    }
                    .buttonStyle(.plain)
                    .disabled(!device.isUsable || model.reopening)
                    .help(help(for: device))
                    Spacer()
                    Text(detail(of: device)).foregroundStyle(Theme.faint)
                }
            }
        }
    }

    private func help(for device: AudioDevice) -> String {
        guard device.isUsable else { return "Tonewood needs an interface with both inputs and outputs" }
        return model.unlessConnecting(
            device.uid == model.deviceUID
                ? "Tonewood plays and records through \(device.name)"
                : "Play and record through \(device.name)")
    }

    private func detail(of device: AudioDevice) -> String {
        device.isUsable
            ? "\(device.inputs) in, \(device.outputs) out"
            : "Can't be used: it needs both inputs and outputs"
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
                    .help(
                        model.unlessConnecting(
                            "What is plugged into \(model.channelName(channel, input: true)). The speakers go silent while a microphone, or an input that is not set, is ready to record."
                        ))
                    Toggle(
                        "Hear it",
                        isOn: Binding {
                            model.heard.contains(channel)
                        } set: {
                            model.setHeard($0, input: channel)
                        }
                    )
                    .help(
                        model.unlessConnecting(
                            model.heard.contains(channel)
                                ? "Stop playing \(model.channelName(channel, input: true)) through Tonewood"
                                : "Hear \(model.channelName(channel, input: true)) through Tonewood as you play. A microphone is only heard in the headphones."
                        ))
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
                    .help(
                        model.unlessConnecting(
                            "What \(model.channelName(channel, input: false)) is connected to, so that Tonewood knows what to send there"
                        ))
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
