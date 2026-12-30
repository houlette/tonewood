import SwiftUI
import TonewoodShell

struct WriteView: View {
    var model: AppModel

    var body: some View {
        Panel(title: "Song sheet") {
        } content: {
            if let song = model.song {
                VStack(spacing: 8) {
                    Text(song.title).font(.system(size: 28, weight: .bold)).lineLimit(2)
                    Text(song.summary).font(.system(size: 14)).foregroundStyle(Theme.secondary)
                    Button("Change title, key or tempo") { model.showsSongSettings = true }
                        .buttonStyle(ShellButtonStyle())
                        .padding(.top, 8)
                    NotBuiltYet(text: notShown(song))
                }
                .padding()
            } else {
                noSong
            }
        }
        .padding(12)
    }

    private func notShown(_ song: Song) -> String {
        var parts: [String] = []
        if !song.sections.isEmpty {
            parts.append(song.sections.count == 1 ? "1 section" : "\(song.sections.count) sections")
        }
        if !song.lines.isEmpty {
            parts.append(song.lines.count == 1 ? "a line of words" : "\(song.lines.count) lines of words")
        }
        if parts.isEmpty { return "Sections, chords and words will be here." }
        return "This song has \(parts.joined(separator: " and ")). The app can't show them yet."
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
                        .help(url.path)
                }
            }
        }
        .padding()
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
                NotBuiltYet(text: "Each part's level will be here.")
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
                        Text(model.speakerState)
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
            Panel(title: model.part.name) {
            } content: {
                NotBuiltYet(
                    text: model.hasRecordings(model.part)
                        ? "The editor for \(model.part.name)'s recordings will be here."
                        : "Nothing is recorded for \(model.part.name) yet. Its editor will be here.")
            }
            .frame(minHeight: 110, maxHeight: 230)
            ToneStrip(model: model)
        }
        .padding(12)
    }

    /// A section's name is where it starts.
    private func barLabel(_ bar: Int) -> String {
        guard let section = model.sections.first(where: { $0.firstBar == bar }) else { return "\(bar)" }
        return "\(bar) · \(section.name)"
    }

    private var timeline: some View {
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                Text("Whole song")
                    .font(.system(size: 12))
                    .foregroundStyle(Theme.faint)
                    .padding(.leading, 12)
                    .frame(width: Self.headerWidth, alignment: .leading)
                WholeSong(sections: model.sections)
            }
            .frame(height: 26)
            Theme.border.frame(height: 1)
            HStack(spacing: 0) {
                Text("Band parts")
                    .padding(.leading, 12)
                    .frame(width: Self.headerWidth, alignment: .leading)
                ForEach(0..<Timeline.barsPerPage, id: \.self) { bar in
                    Text(barLabel(model.firstBar + bar + 1))
                        .lineLimit(1)
                        .padding(.leading, 6)
                        .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                }
            }
            .font(.system(size: 12, design: .monospaced))
            .foregroundStyle(Theme.faint)
            .frame(height: 24)
            Theme.border.frame(height: 1)
            HStack(spacing: 0) {
                VStack(spacing: 0) {
                    ForEach(model.parts) { part in
                        PartHeader(part: part, selected: model.part == part) {
                            model.selectedPart = part.id
                        }
                    }
                }
                .frame(width: Self.headerWidth)
                TimelineCanvas(model: model).overlay { RecordingNames(model: model) }
            }
        }
        .background(Theme.surface)
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Theme.border))
    }
}

/// The song's sections, each as wide as it is long.
private struct WholeSong: View {
    var sections: [SongSection]

    /// A shorter one has no room for its name.
    private static let barsForName = 8

    var body: some View {
        GeometryReader { space in
            let bars = sections.reduce(0) { $0 + $1.bars }
            let barWidth = Double(space.size.width) / Double(max(1, bars))
            HStack(spacing: 0) {
                ForEach(sections) { section in
                    Text(section.bars >= Self.barsForName ? section.name : "")
                        .font(.system(size: 12))
                        .foregroundStyle(Theme.secondary)
                        .lineLimit(1)
                        .padding(.horizontal, 5)
                        .frame(
                            width: barWidth * Double(section.bars), height: space.size.height,
                            alignment: .leading)
                        .overlay(alignment: .leading) { Theme.border.frame(width: 1) }
                        .contentShape(Rectangle())
                        .help(section.name)
                        .accessibilityElement(children: .ignore)
                        .accessibilityLabel("\(section.name), from bar \(section.firstBar), \(section.bars) bars")
                }
            }
        }
    }
}

/// The words on the timeline: Metal draws only rectangles.
private struct RecordingNames: View {
    var model: AppModel

    var body: some View {
        GeometryReader { space in
            let lane = Double(space.size.height) / Double(max(1, model.parts.count))
            let width = Double(space.size.width)
            ZStack(alignment: .topLeading) {
                ForEach(Array(model.parts.enumerated()), id: \.element.id) { index, part in
                    let top = lane * Double(index)
                    if model.song != nil, !model.hasRecordings(part) {
                        Text("Nothing recorded yet")
                            .font(.system(size: 12))
                            .foregroundStyle(Theme.faint)
                            .padding(.leading, 12)
                            .frame(height: lane)
                            .offset(y: top)
                    }
                    ForEach(model.recordings.filter { $0.part == part.id }) { block in
                        name(of: block, width: (block.to - block.from) * width, lane: lane)
                            .offset(x: block.from * width, y: top + Timeline.blockInset)
                    }
                }
            }
        }
    }

    private func name(of block: RecordingBlock, width: Double, lane: Double) -> some View {
        Text((block.problem == nil ? "" : "▲ ") + block.title)
            .font(.system(size: 12, weight: .semibold))
            .foregroundStyle(block.problem == nil ? Theme.text : Theme.amber)
            .lineLimit(1)
            .padding(.horizontal, 7)
            .frame(width: max(0, width), height: Timeline.nameHeight, alignment: .leading)
            .clipped()
            // The whole block says why, not only its name.
            .frame(height: max(Timeline.nameHeight, lane - 2 * Timeline.blockInset), alignment: .top)
            .contentShape(Rectangle())
            .help(block.problem ?? block.title)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(block.problem ?? block.title)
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
                Text(part.name).font(.system(size: 13, weight: .semibold)).lineLimit(1)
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
                Chip(text: model.part.name)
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
