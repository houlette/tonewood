import SwiftUI
import TonewoodShell

/// The song's name in the top bar. Opens its settings.
struct SongButton: View {
    @Bindable var model: AppModel

    var body: some View {
        Button { model.showsSongSettings.toggle() } label: {
            ViewThatFits(in: .horizontal) {
                label(summary: true)
                label(summary: false)
            }
            .frame(minHeight: 30)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(model.song.map { "\($0.title): \($0.summary). Click to change these." } ?? "Start or open a song")
        .popover(isPresented: $model.showsSongSettings, arrowEdge: .bottom) {
            if model.song == nil {
                OpenButtons(model: model).padding(16)
            } else {
                SongSettings(model: model)
            }
        }
    }

    private func label(summary: Bool) -> some View {
        HStack(spacing: 6) {
            Text(model.song?.title ?? "No song").font(.system(size: 13, weight: .semibold))
            if summary, let song = model.song {
                Text(song.summary).font(.system(size: 12)).foregroundStyle(Theme.faint)
            }
            Text("▾").font(.system(size: 11)).foregroundStyle(Theme.faint)
        }
        .truncationMode(.tail)
    }
}

struct OpenButtons: View {
    var model: AppModel

    var body: some View {
        HStack(spacing: 8) {
            Button("New song…") { choose(.newSong) }
                .help(unlessWaiting("Name a new song and choose where to keep it (⌘N)"))
            Button("Open a song…") { choose(.openSong) }
                .help(unlessWaiting("Choose a song from your disk (⌘O)"))
        }
        .buttonStyle(ShellButtonStyle())
        .disabled(model.waitingForDisk)
    }

    private func unlessWaiting(_ help: String) -> String {
        model.waitingForDisk ? "Wait until the song that is on its way has opened" : help
    }

    private func choose(_ question: AppModel.FileQuestion) {
        model.showsSongSettings = false
        model.ask?(question)
    }
}

/// Title, key, tempo and time signature. Every change is saved and can be
/// undone.
struct SongSettings: View {
    var model: AppModel
    /// What is typed belongs to this song, even if another one opens.
    @State private var url: URL?

    private static let tonics = [
        "C", "C#", "Db", "D", "Eb", "E", "F", "F#", "Gb", "G", "Ab", "A", "Bb", "B",
    ]
    private static let modes = ["major", "minor", "dorian", "mixolydian", "lydian", "phrygian"]
    private static let signatures = [(2, 4), (3, 4), (4, 4), (5, 4), (6, 4), (6, 8), (7, 8), (9, 8), (12, 8)]
        .map { Song.TimeSignature(beats: $0.0, unit: $0.1) }

    var body: some View {
        if let song = model.song {
            VStack(alignment: .leading, spacing: 14) {
                Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 12) {
                    GridRow {
                        name("Title")
                        TypedField(label: "Title", value: song.title, set: model.setTitle, isCurrent: isCurrent)
                            .help("What the song is called. Press Return to change it.")
                            .frame(width: 260)
                    }
                    GridRow {
                        name("Key")
                        HStack(spacing: 8) {
                            Picker("Key", selection: tonic(song.key)) {
                                choices(Self.tonics, and: song.key.tonic)
                            }
                            .frame(width: 80, alignment: .leading)
                            .help("The note the song is centered on")
                            Picker("Major or minor", selection: mode(song.key)) {
                                choices(Self.modes, and: song.key.mode)
                            }
                            .frame(width: 140, alignment: .leading)
                            .help("The scale the song uses, such as major or minor")
                        }
                    }
                    GridRow {
                        name("Tempo")
                        HStack(spacing: 8) {
                            TypedField(
                                label: "Tempo", value: song.tempo, set: model.setTempo, isCurrent: isCurrent
                            )
                            .frame(width: 80)
                            .help("How fast the song goes. Press Return to change it.")
                            Text("quarter notes a minute").font(.system(size: 12)).foregroundStyle(Theme.faint)
                        }
                    }
                    GridRow {
                        name("Time")
                        Picker("Time signature", selection: signature(song.timeSignature)) {
                            choices(Self.signatures, and: song.timeSignature)
                        }
                        .frame(width: 80, alignment: .leading)
                        .help("How many beats a bar has, and which note is one beat")
                    }
                }
                .labelsHidden()
                if !song.sections.isEmpty {
                    Text("Sections with a tempo or time of their own keep it.")
                        .font(.system(size: 12))
                        .foregroundStyle(Theme.faint)
                }
                Theme.border.frame(height: 1)
                OpenButtons(model: model)
            }
            .padding(16)
            .fixedSize()
            .onAppear { url = model.songURL }
        }
    }

    private func isCurrent() -> Bool { url != nil && url == model.songURL }

    private func name(_ text: String) -> some View {
        Text(text).font(.system(size: 13)).foregroundStyle(Theme.secondary)
    }

    /// Songs can hold values that are not in the usual list.
    private func choices<Value: Hashable & CustomStringConvertible>(
        _ usual: [Value], and current: Value
    ) -> some View {
        ForEach(usual.contains(current) ? usual : [current] + usual, id: \.self) {
            Text($0.description).tag($0)
        }
    }

    private func tonic(_ key: Song.Key) -> Binding<String> {
        Binding { key.tonic } set: { model.edit(.key(tonic: $0, mode: key.mode)) }
    }

    private func mode(_ key: Song.Key) -> Binding<String> {
        Binding { key.mode } set: { model.edit(.key(tonic: key.tonic, mode: $0)) }
    }

    private func signature(_ current: Song.TimeSignature) -> Binding<Song.TimeSignature> {
        Binding { current } set: { model.edit(.timeSignature($0)) }
    }
}

/// A text field that takes what was typed on Return, on leaving it and when it
/// goes away, and then shows what became of it.
private struct TypedField: View {
    var label: String
    var value: String
    var set: (String) -> Void
    /// Whether `value` still belongs to what is open.
    var isCurrent: () -> Bool
    @State private var typed: String?
    @FocusState private var focused: Bool

    var body: some View {
        TextField(label, text: Binding { typed ?? value } set: { typed = $0 })
            .textFieldStyle(.roundedBorder)
            .focused($focused)
            .onSubmit(take)
            .onChange(of: focused) { if !focused { take() } }
            .onDisappear(perform: take)
    }

    private func take() {
        guard let new = typed else { return }
        typed = nil
        if new != value, isCurrent() { set(new) }
    }
}
