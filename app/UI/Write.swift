import SwiftUI
import TonewoodShell

/// The song sheet: its sections, and their words with the chords over them.
struct WriteView: View {
    @Bindable var model: AppModel
    /// The section being named anew.
    @State private var renaming: SongSection?
    @State private var name = ""
    /// The section being given a tempo.
    @State private var timing: SongSection?
    @State private var tempo = ""

    var body: some View {
        Panel(title: "Song sheet") {
            if model.song != nil {
                arrangements
                Picker("Capo", selection: Binding { model.capo } set: { model.setCapo($0) }) {
                    ForEach(AppModel.capos, id: \.self) { Text($0 == 0 ? "None" : "Fret \($0)").tag($0) }
                }
                .fixedSize()
                .help("Chords are shown as you finger them with the capo there")
            }
            Button("⟲ Keep what I just played") { model.keepWhatIPlayed() }
                .buttonStyle(ShellButtonStyle())
                .disabled(model.song == nil || model.keeping || model.recording != .off)
                .help(
                    model.song == nil
                        ? "Open a song first, so that what you played has somewhere to go"
                        : model.keeping
                            ? "Still keeping what you played"
                            : model.unlessRecording("Puts what you just played without recording on \(model.part.name)"))
        } content: {
            if let song = model.song {
                VStack(alignment: .leading, spacing: 0) {
                    sections
                    Theme.border.frame(height: 1)
                    sheet(song)
                }
            } else {
                noSong
            }
        }
        .padding(12)
        .alert("Rename section", isPresented: Binding { renaming != nil } set: { if !$0 { renaming = nil } }) {
            TextField("Name", text: $name)
            Button("Rename") { renaming.map { model.rename($0, to: name) } }
            Button("Cancel", role: .cancel) {}
        }
        .alert(
            "Tempo of \(timing?.name ?? "")", isPresented: Binding { timing != nil } set: { if !$0 { timing = nil } }
        ) {
            TextField("Beats a minute", text: $tempo)
            Button("Set") { timing.map { model.setTempo(tempo, of: $0) } }
            Button("Cancel", role: .cancel) {}
        }
    }

    private var arrangements: some View {
        HStack(spacing: 4) {
            Text("Arrangement").font(.system(size: 12)).foregroundStyle(Theme.faint)
            ForEach(model.arrangements, id: \.id) { one in
                let used = one.id == model.arrangement?.id
                Button(one.name) { model.use(one) }
                    .buttonStyle(ShellButtonStyle(selected: used))
                    .help(model.unlessRecording(help(for: one, used: used)))
                    .accessibilityLabel("Arrangement \(one.name)")
                    .accessibilityAddTraits(used ? .isSelected : [])
                    .contextMenu {
                        if used {
                            Button("Delete This Arrangement") { model.deleteArrangement() }
                                .disabled(model.arrangements.count < 2)
                        }
                    }
            }
            Button("+") { model.addArrangement() }
                .buttonStyle(ShellButtonStyle())
                .help(model.unlessRecording("Try the sections in another order, and keep this one as it is"))
                .accessibilityLabel("Try another arrangement")
        }
        .disabled(model.recording != .off)
    }

    private func help(for one: Song.Arrangement, used: Bool) -> String {
        guard used else { return "Play the sections in the order of arrangement \(one.name)" }
        return "Arrangement \(one.name) is in use" + (model.arrangements.count > 1 ? ". Right-click to delete it." : "")
    }

    private var sections: some View {
        Flow(spacing: 6) {
            ForEach(model.sections) { section in
                Menu {
                    choices(section)
                } label: {
                    VStack(alignment: .leading, spacing: 0) {
                        Text(section.name).font(.system(size: 13)).lineLimit(1)
                        Text(([bars(section)] + [model.details(of: section)].filter { !$0.isEmpty }).joined(separator: ", "))
                            .font(.system(size: 12))
                            .foregroundStyle(Theme.faint)
                    }
                }
                .menuStyle(.button)
                .buttonStyle(ShellButtonStyle(selected: isPlaying(section)))
                .fixedSize()
                .draggable(String(section.id))
                .dropDestination(for: String.self) { dropped, _ in
                    guard let id = dropped.first.flatMap({ UInt64($0) }) else { return false }
                    model.move(id, to: section.id)
                    return true
                }
                .help(model.unlessRecording("Click to change \(section.name), or drag it to where it should be played"))
                .accessibilityLabel("\(section.name), \(bars(section))")
            }
            Menu("+ Add a section") {
                ForEach(SectionKind.allCases) { kind in
                    Button(kind.rawValue) { model.add(kind) }
                }
            }
            .menuStyle(.button)
            .buttonStyle(ShellButtonStyle())
            .fixedSize()
            .help(model.unlessRecording("Add a verse, a chorus or another section to the song"))
        }
        .disabled(model.recording != .off)
        .padding(12)
    }

    @ViewBuilder private func choices(_ section: SongSection) -> some View {
        Button("Go There") { model.go(to: section) }
        Button("Write Its Words…") { model.editingWords = section.id }
        Divider()
        Button("Move Earlier") { model.move(section, by: -1) }.disabled(section.id == model.sections.first?.id)
        Button("Move Later") { model.move(section, by: 1) }.disabled(section.id == model.sections.last?.id)
        Button("Duplicate") { model.duplicate(section) }
        Menu("Length") {
            ForEach([1, 2, 4, 6, 8, 12, 16, 24, 32], id: \.self) { count in
                Button("\(count) bar\(count == 1 ? "" : "s")") { model.setBars(count, of: section) }
            }
            Divider()
            Button("One Bar More") { model.setBars(section.bars + 1, of: section) }
            Button("One Bar Less") { model.setBars(section.bars - 1, of: section) }
        }
        Menu("Tempo") {
            Toggle("The Song's", isOn: chosen(!model.hasOwnTempo(section)) { model.setTempo(nil, of: section) })
            Divider()
            ForEach([2, 4, 6, -2, -4, -6], id: \.self) { by in
                Button("\(abs(by)) bpm \(by > 0 ? "Faster" : "Slower") Than the Song") {
                    model.setTempo(faster: by, of: section)
                }
            }
            Button("Other…") {
                tempo = model.tempo(of: section)
                timing = section
            }
            Divider()
            Toggle("Steady to the End", isOn: chosen(model.slowing(of: section) == nil) { model.setSlowing(nil, of: section) })
            ForEach(AppModel.slowings.filter { $0 <= section.bars }, id: \.self) { bars in
                Toggle(
                    bars == 1 ? "Slow Down in the Last Bar" : "Slow Down in the Last \(bars) Bars",
                    isOn: chosen(model.slowing(of: section) == bars) { model.setSlowing(bars, of: section) })
            }
        }
        Menu("Time") {
            Toggle("The Song's", isOn: chosen(model.time(of: section) == nil) { model.setTime(nil, of: section) })
            ForEach(AppModel.times, id: \.self) { time in
                Toggle(
                    time.description,
                    isOn: chosen(model.time(of: section) == time) { model.setTime(time, of: section) })
            }
        }
        Menu("Last Bar") {
            Toggle(
                "Like the Others", isOn: chosen(model.lastBar(of: section) == nil) { model.setLastBar(nil, of: section) })
            ForEach(AppModel.times, id: \.self) { time in
                Toggle(
                    time.description,
                    isOn: chosen(model.lastBar(of: section) == time) { model.setLastBar(time, of: section) })
            }
        }
        .disabled(section.bars < 2)
        Button("Rename…") {
            name = section.name
            renaming = section
        }
        Divider()
        Button("Delete") { model.delete(section) }
    }

    /// A menu item with a tick if it is the one in use.
    private func chosen(_ on: Bool, choose: @escaping () -> Void) -> Binding<Bool> {
        Binding { on } set: { _ in choose() }
    }

    private func bars(_ section: SongSection) -> String { "\(section.bars) bar\(section.bars == 1 ? "" : "s")" }

    private func isPlaying(_ section: SongSection) -> Bool {
        (section.firstBar..<section.firstBar + section.bars).contains(model.position.bar)
    }

    private func sheet(_ song: Song) -> some View {
        ScrollViewReader { scroll in
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    HStack(alignment: .firstTextBaseline, spacing: 12) {
                        Text(song.title).font(.system(size: 28, weight: .bold)).lineLimit(2)
                        Text(song.summary).font(.system(size: 14)).foregroundStyle(Theme.secondary)
                        Button("Change title, key or tempo") { model.showsSongSettings = true }
                            .buttonStyle(ShellButtonStyle())
                            .help("Open the song's settings, which also have its time signature")
                    }
                    if model.sections.isEmpty {
                        Text("Add a section for its chords and words. Or just press R and play.")
                            .font(.system(size: 14))
                            .foregroundStyle(Theme.faint)
                    }
                    ForEach(model.sections) { section in
                        SheetSection(model: model, section: section).id(section.id)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(20)
            }
            .onChange(of: model.editingWords) { model.editingWords.map { scroll.scrollTo($0, anchor: .top) } }
        }
    }

    private var noSong: some View {
        VStack(spacing: 12) {
            Text(model.waitingForDisk ? "Opening…" : "No song is open.").font(.system(size: 20, weight: .semibold))
            OpenButtons(model: model)
            if !model.recentSongs.isEmpty {
                Text("Recent songs")
                    .font(.system(size: 12))
                    .foregroundStyle(Theme.faint)
                    .padding(.top, 12)
                ForEach(model.recentSongs.prefix(5), id: \.self) { url in
                    Button(AppModel.name(of: url)) { model.openSong(at: url) }
                        .buttonStyle(ShellButtonStyle())
                        .disabled(model.waitingForDisk)
                        .help(model.waitingForDisk ? "Wait until the song that is on its way has opened" : "Open \(url.path)")
                }
            }
        }
        .padding()
    }
}

/// A section of the sheet, to read or while its words are typed.
private struct SheetSection: View {
    @Bindable var model: AppModel
    var section: SongSection
    @State private var typed = ""
    @FocusState private var focused: Bool

    private var isEditing: Bool { model.editingWords == section.id }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Text(section.name).font(.system(size: 15, weight: .semibold))
                Text(details).font(.system(size: 12)).foregroundStyle(Theme.faint)
                if !isEditing {
                    Button(section.words.isEmpty ? "Add words" : "Edit") { model.editingWords = section.id }
                        .buttonStyle(ShellButtonStyle())
                        .disabled(model.recording != .off)
                        .help(model.unlessRecording("Type the words and chords of \(section.name)"))
                        .accessibilityLabel("\(section.words.isEmpty ? "Add" : "Edit") the words of \(section.name)")
                }
            }
            if isEditing {
                editor
            } else {
                ForEach(Array(section.phrases.enumerated()), id: \.offset) { _, phrase in
                    CellLine(cells: phrase.shown, size: 17)
                }
            }
        }
        .onChange(of: isEditing, initial: true) {
            guard isEditing else { return }
            typed = section.words
            focused = true
        }
    }

    private var details: String {
        "bar \(section.firstBar), \(section.bars) long" + (model.capo > 0 ? ", capo \(model.capo) shapes" : "")
    }

    private var editor: some View {
        VStack(alignment: .leading, spacing: 8) {
            TextEditor(text: $typed)
                .font(.system(size: 15, design: .monospaced))
                .scrollContentBackground(.hidden)
                .padding(8)
                .frame(minHeight: 120, maxHeight: 260)
                .background(Theme.deep, in: RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Theme.border))
                .focused($focused)
                .help("A line for each phrase, with chords in brackets, such as [G]")
                .accessibilityLabel("Words and chords of \(section.name)")
            Text(
                "A line for each phrase, and each chord in brackets before its word: [G]We left the [Em7]porchlight. "
                    + "Chords are spread evenly over the line. To say where bars begin, use | : | [G]We left the | [Em7]porchlight"
            )
            .font(.system(size: 12))
            .foregroundStyle(Theme.faint)
            .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                Button("Done") { if model.setWords(typed, of: section) { model.editingWords = nil } }
                    .buttonStyle(ShellButtonStyle(selected: true))
                    .keyboardShortcut(.return, modifiers: .command)
                    .help("Keep these words and chords (⌘Return)")
                Button("Cancel") { model.editingWords = nil }
                    .buttonStyle(ShellButtonStyle())
                    .keyboardShortcut(.cancelAction)
                    .help("Leave \(section.name) as it was (Esc)")
            }
        }
        .frame(maxWidth: 760, alignment: .leading)
    }
}
