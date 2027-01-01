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
            DevicePicker(model: model)
            if model.output?.inputs == 0 { MicPicker(model: model) }
            if model.asksWhatOutputsFeed {
                WhatOutputsFeed(model: model)
            } else if model.hasOnlySpeakers {
                Text("You're on speakers. They go silent while a mic is ready to record, so use headphones to hear the band as you sing.")
                    .foregroundStyle(Theme.faint)
                    .fixedSize(horizontal: false, vertical: true)
            } else if model.isReady && !model.hasHeadphones {
                Text("▲ Tonewood doesn't know which output your headphones are on. They go silent while a mic is ready to record.")
                    .foregroundStyle(Theme.amber)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Divider().overlay(Theme.border)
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
        // The top bar it opens from has one line only, and hands that down.
        .lineLimit(nil)
    }
}

/// Chooses the part a take goes on and the input it comes from.
struct RecordView: View {
    @Bindable var model: AppModel
    private static let lastBar = 9_999

    private var explanation: String {
        guard let bars = model.stretchName else {
            return model.recordsNotes
                ? "It starts at the bar the playhead is in, after counting one bar in. The notes there give way to the new ones, as far as you play."
                : "The take starts at the bar the playhead is in, after counting one bar in."
        }
        if model.recordsNotes {
            return "You play along before and after \(bars), and only the notes in \(bars) will change. It stops by itself."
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
            if model.canTakeNotes(model.part) {
                Picker("Take", selection: Binding { model.recordsNotes } set: { model.setRecordsNotes($0) }) {
                    Text("The notes you play").tag(true)
                    Text("Sound from an input").tag(false)
                }
                .help("Notes from a MIDI keyboard or the Mac's own, for \(model.part.name)'s instrument, or sound, as of a real piano")
            }
            if model.recordsNotes {
                Text("Play a MIDI keyboard, or press ⇧⌘K to play with the Mac's own. No mic is needed.")
                    .foregroundStyle(Theme.faint)
                    .fixedSize(horizontal: false, vertical: true)
            } else if model.device == nil {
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
                .help(model.unlessConnecting("The input the take is recorded from, or two for stereo"))
                if model.isReady { LevelAdvice(model: model) }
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
                .disabled(model.recordsNotes)
                .help(
                    model.recordsNotes
                        ? "Only for sound so far: notes are recorded once through"
                        : model.repeats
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
        // The top bar it opens from has one line only, and hands that down.
        .lineLimit(nil)
    }
}

/// Chooses what to play through, where there is little room.
private struct DevicePicker: View {
    var model: AppModel

    var body: some View {
        Picker(
            "Play through",
            selection: Binding {
                model.output?.uid
            } set: { uid in
                if let device = model.devices.first(where: { $0.uid == uid }) { model.use(device) }
            }
        ) {
            if model.output == nil { Text("Nothing yet").tag(String?.none) }
            ForEach(model.devices.filter(\.isUsable)) { Text($0.name).tag(String?.some($0.uid)) }
        }
        .disabled(model.reopening || model.recording != .off)
        .help(
            model.recording != .off
                ? model.unlessRecording("")
                : model.unlessConnecting("What you hear the song through. Each one remembers its mic and how you set it up."))
    }
}

/// For an output without inputs, such as a headset's, whose mic is a device of its own.
private struct MicPicker: View {
    var model: AppModel

    var body: some View {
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
        .disabled(model.reopening || model.recording != .off || model.mics.isEmpty)
        .help(
            model.recording != .off
                ? model.unlessRecording("")
                : model.unlessConnecting(
                    model.mics.isEmpty
                        ? "No microphone was found. Connect one, and it shows up here."
                        : "The mic to record, such as your headset's or the Mac's own"))
    }
}

/// Asked once for each pair of headphones or speakers.
struct WhatOutputsFeed: View {
    var model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("▲ Is \(model.output?.name ?? "this") headphones or speakers?")
                .foregroundStyle(Theme.amber)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Button("Headphones") { model.setUse(.output(.headphones), channels: [0, 1]) }
                    .help(model.unlessRecording("You wear them, so they stay on while a mic is ready to record"))
                Button("Speakers") { model.setUse(.output(.speakers), channels: [0, 1]) }
                    .help(model.unlessRecording("A mic could hear them, so they go silent while one is ready to record"))
            }
            .buttonStyle(ShellButtonStyle())
            .disabled(model.recording != .off)
            Text("Tonewood remembers your answer.").foregroundStyle(Theme.faint)
        }
    }
}

/// Chooses the interface and says what is plugged into it.
struct SetupView: View {
    @Bindable var model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Text("Set up inputs and outputs").font(.system(size: 20, weight: .bold))
                Spacer()
                Picker("Show", selection: $model.setupPage) {
                    ForEach(AppModel.SetupPage.allCases, id: \.self) { Text($0.rawValue) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .fixedSize()
                .help("Set up what you play through, or what the buttons and knobs of a MIDI keyboard do")
            }
            ScrollView {
                switch model.setupPage {
                case .sound: sound
                case .keyboard: KeyboardControls(model: model)
                }
            }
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
        .onChange(of: model.setupPage) { model.stopLearning() }
    }

    private var sound: some View {
        VStack(alignment: .leading, spacing: 20) {
            devices
            if model.device != nil, model.isReady || model.reopening {
                HStack(alignment: .top, spacing: 24) {
                    outputs
                    if !model.hasNoInputs { inputs }
                }
                .disabled(model.reopening)
                Text(safety)
                    .foregroundStyle(Theme.faint)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// Only an interface can send a mic to the speakers by itself.
    private var safety: String {
        let always = "Everything but headphones goes silent while a mic is ready to record."
        guard let output = model.output, output.inputs > 0 else { return always }
        return always
            + " Tonewood can't silence sound your interface sends to the speakers by itself, such as MOTU's CueMix."
    }

    private var devices: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("What do you play through?").fontWeight(.semibold)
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
                    .help(help(for: device))
                    Spacer()
                    Text(detail(of: device)).foregroundStyle(Theme.faint)
                }
            }
            if model.output?.inputs == 0 { MicPicker(model: model).frame(maxWidth: 380) }
        }
    }

    private func help(for device: AudioDevice) -> String {
        guard device.isUsable else {
            return device.outputs == 0
                ? "Tonewood needs outputs to play through"
                : "Tonewood needs 44.1, 48, 88.2 or 96 kHz, which \(device.name) doesn't offer"
        }
        let does = device.inputs == 0 ? "play" : "play and record"
        return model.unlessConnecting(
            device == model.output
                ? "You \(does) through \(device.name)"
                : "\(does.prefix(1).uppercased() + does.dropFirst()) through \(device.name), set up as you left it")
    }

    private func detail(of device: AudioDevice) -> String {
        guard device.isUsable else {
            return device.outputs == 0 ? "Can't be used: it has no outputs" : "Can't be used at its sample rates"
        }
        let channels = device.inputs == 0 ? "\(device.outputs) out" : "\(device.inputs) in, \(device.outputs) out"
        return model.whatItFeeds(device).map { "\($0) · \(channels)" } ?? channels
    }

    private var outputs: some View {
        VStack(alignment: .leading, spacing: 8) {
            if model.asksWhatOutputsFeed {
                WhatOutputsFeed(model: model)
            } else {
                Text("Where does each output go?").fontWeight(.semibold)
                OutputRows(model: model)
                    // Which pairs are shown apart is about this device only.
                    .id(model.output?.uid)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var inputs: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("What's plugged into each input?").fontWeight(.semibold)
            ForEach(0..<(model.device?.inputs ?? 0), id: \.self) { channel in
                HStack {
                    NameField(model: model, channel: channel)
                        .id("\(model.deviceUID ?? "") \(channel)")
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
                    .frame(width: 124)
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
                    ChannelMeter(model: model, channel: channel)
                }
            }
        }
        .fixedSize(horizontal: true, vertical: false)
    }
}

/// What an input is called, kept when Return is pressed or the field is left.
private struct NameField: View {
    var model: AppModel
    var channel: Int
    @State private var text = ""
    @FocusState private var typing: Bool

    private var name: String { model.channelName(channel, input: true) }

    var body: some View {
        TextField("Input \(channel + 1)", text: $text)
            .textFieldStyle(.roundedBorder)
            .frame(width: 112)
            .focused($typing)
            .onAppear { text = name }
            .onChange(of: name) { if !typing { text = name } }
            .onSubmit(keep)
            .onChange(of: typing) { if !typing { keep() } }
            .help(model.unlessConnecting("Name input \(channel + 1) after what is on it, such as Vocal mic"))
            .accessibilityLabel("Name of input \(channel + 1)")
    }

    private func keep() {
        model.setName(text, input: channel)
        if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { text = "Input \(channel + 1)" }
    }
}

/// Outputs by stereo pair. Left and right can go to different places.
private struct OutputRows: View {
    var model: AppModel
    /// The first outputs of pairs shown apart though both are the same.
    @State private var apart: Set<Int> = []

    private var rows: [[Int]] {
        model.outputGroups.flatMap { $0.count == 2 && apart.contains($0[0]) ? [[$0[0]], [$0[1]]] : [$0] }
    }

    var body: some View {
        ForEach(rows, id: \.self) { channels in
            let name = model.name(ofOutputs: channels)
            HStack {
                Text(name).lineLimit(1).frame(width: 112, alignment: .leading).accessibilityHidden(true)
                Picker(
                    name,
                    selection: Binding {
                        model.outputRole(channels[0])
                    } set: {
                        model.setUse(.output($0), channels: channels)
                    }
                ) {
                    ForEach(OutputRole.allCases, id: \.self) { Text($0.title) }
                }
                .labelsHidden()
                .frame(width: 124)
                .help(
                    model.unlessConnecting(
                        "What \(name) \(channels.count == 2 ? "are" : "is") connected to. Only headphones stay on while a mic is ready to record."
                    ))
                if channels.count == 2 {
                    Button("Split") { apart.insert(channels[0]) }
                        .buttonStyle(.plain)
                        .foregroundStyle(Theme.secondary)
                        .help("Set \(name) one by one, if they go to different places")
                        .accessibilityLabel("Split \(name)")
                } else if channels[0] % 2 == 0, channels[0] + 1 < model.device?.outputs ?? 0 {
                    Button("Join") {
                        apart.remove(channels[0])
                        model.setUse(.output(model.outputRole(channels[0])), channels: [channels[0], channels[0] + 1])
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(Theme.secondary)
                    .help("Use outputs \(channels[0] + 1) and \(channels[0] + 2) as one stereo pair, both set like the first")
                    .accessibilityLabel("Join outputs \(channels[0] + 1) and \(channels[0] + 2)")
                }
            }
        }
    }
}
