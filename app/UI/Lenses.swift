import SwiftUI
import TonewoodShell

struct WriteView: View {
    var model: AppModel

    var body: some View {
        Panel(title: "Song sheet") {
            Button("⟲ Keep what I just played") { model.keepWhatIPlayed() }
                .buttonStyle(ShellButtonStyle())
                .disabled(model.song == nil || model.keeping || model.recording != .off)
                .help("Puts what you just played without recording on \(model.part.name)")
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
                banner
                Spacer()
                Text(middle)
                    .font(.system(size: isCounting ? 360 : 220, weight: .bold))
                    .monospacedDigit()
                    .frame(maxWidth: .infinity, alignment: isCounting ? .center : .leading)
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
        .overlay {
            if model.isLive {
                Rectangle().strokeBorder(Theme.recording, lineWidth: 10).allowsHitTesting(false)
            }
        }
    }

    private var banner: some View {
        HStack(spacing: 48) {
            Text(state).font(.system(size: 72, weight: .bold)).layoutPriority(1)
            Spacer()
            if model.isReady {
                Text(what)
                    .font(.system(size: 56, weight: .semibold))
                    .foregroundStyle(model.isLive ? Color.white : Theme.secondary)
            }
        }
        .padding(.horizontal, model.isLive ? 24 : 0)
        .background(model.isLive ? Theme.recording : Color.clear)
    }

    private var state: String {
        switch model.recording {
        case .on: model.punchTitle ?? "● Recording"
        case .countIn: "Count-in"
        case .finishing: "Saving the take…"
        case .off: model.playing ? "Playing" : model.isReady ? "Ready" : "Not connected"
        }
    }

    /// The take there is, or what Record would make one of.
    private var what: String {
        let bars = model.stretchName.map { ", \($0)" } ?? ""
        if model.recording != .off { return model.takeName + bars }
        if model.playing { return "" }
        let inputs = model.recordInputs.map { "\($0 + 1)" }.joined(separator: " + ")
        return "\(model.takeName) from input \(inputs)\(bars)"
    }

    private var isCounting: Bool {
        if case .countIn = model.recording { true } else { false }
    }

    private var middle: String {
        guard case .countIn(let left) = model.recording else { return model.position.description }
        return left > 0 ? "\(left)" : "Get ready"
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
                if !model.takes.isEmpty {
                    Text("Drag across a take to use it there")
                        .font(.system(size: 12))
                        .foregroundStyle(Theme.faint)
                }
            } content: {
                if model.takes.isEmpty {
                    NotBuiltYet(text: "Nothing is recorded for \(model.part.name) yet. Its takes will be here.")
                } else {
                    TakeLanes(model: model, headerWidth: Self.headerWidth)
                }
            }
            .frame(minHeight: 110, maxHeight: 230)
            ToneStrip(model: model)
        }
        .padding(12)
    }

    private var timeline: some View {
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                Text("Whole song")
                    .font(.system(size: 12))
                    .foregroundStyle(Theme.faint)
                    .padding(.leading, 12)
                    .frame(width: Self.headerWidth, alignment: .leading)
                WholeSong(model: model)
            }
            .frame(height: 26)
            Theme.border.frame(height: 1)
            HStack(spacing: 0) {
                HStack(spacing: 0) {
                    Text("Band parts")
                        .font(.system(size: 12, design: .monospaced))
                        .foregroundStyle(Theme.faint)
                    Spacer()
                    if !model.following {
                        Button("Show playhead") { model.showPlayhead() }
                            .buttonStyle(.plain)
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(Theme.selectedText)
                            .help("Go back to where the playhead is, and follow it")
                    }
                }
                .padding(.horizontal, 12)
                .frame(width: Self.headerWidth)
                // Over a bar that is partly scrolled out of view.
                .zIndex(1)
                Ruler(model: model)
            }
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
                TimelineCanvas(model: model)
                    .overlay { ChosenBars(model: model) }
                    .overlay { RecordingNames(model: model) }
            }
        }
        .background(Theme.surface)
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Theme.border))
    }
}

/// The song's sections, each as wide as it is long, and which bars show below.
private struct WholeSong: View {
    var model: AppModel

    /// A shorter one has no room for its name.
    private static let barsForName = 8

    var body: some View {
        GeometryReader { space in
            let bars = max(1, model.songBars)
            let barWidth = Double(space.size.width) / Double(bars)
            HStack(spacing: 0) {
                ForEach(model.sections) { section in
                    Button {
                        model.go(to: section)
                    } label: {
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
                    }
                    .buttonStyle(.plain)
                    .help("Go to \(section.name)")
                    .accessibilityLabel(
                        "Go to \(section.name), from bar \(section.firstBar), \(section.bars) bars")
                }
            }
            if bars > Timeline.barsInView {
                let end = min(Double(bars), model.viewStart + Double(Timeline.barsInView))
                RoundedRectangle(cornerRadius: 4)
                    .strokeBorder(Theme.secondary.opacity(0.7))
                    .frame(width: max(4, (end - model.viewStart) * barWidth), height: space.size.height - 4)
                    .offset(x: model.viewStart * barWidth, y: 2)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
        }
        .clipped()
    }
}

/// The bars that show. Clicking one moves the playhead there, and dragging
/// across some chooses them.
private struct Ruler: View {
    var model: AppModel
    /// The bar a drag began in, from 1.
    @State private var from: Int?

    var body: some View {
        GeometryReader { space in
            let timeline = Timeline(width: Double(space.size.width), height: 0, start: model.viewStart)
            ZStack(alignment: .topLeading) {
                ForEach(model.firstBar..<model.firstBar + Timeline.barsShown, id: \.self) { bar in
                    Button {
                        model.go(toBar: bar + 1)
                    } label: {
                        Text(label(bar + 1))
                            .lineLimit(1)
                            .padding(.leading, 6)
                            .frame(width: timeline.barWidth, height: space.size.height, alignment: .leading)
                            .overlay(alignment: .leading) { Theme.border.opacity(0.6).frame(width: 1) }
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .help("Go to bar \(bar + 1), or drag to choose the bars to record")
                    .offset(x: timeline.x(ofBar: Double(bar)))
                }
            }
            .background { ChosenBars(model: model) }
            .contentShape(Rectangle())
            // Before the buttons, which still get a click that stays put.
            .highPriorityGesture(
                DragGesture(minimumDistance: 5)
                    .onChanged { drag in
                        guard model.recording == .off else { return }
                        let bar = { (x: CGFloat) in
                            Int(timeline.bar(atX: min(max(0, x), space.size.width - 1))) + 1
                        }
                        let first = from ?? bar(drag.startLocation.x)
                        from = first
                        model.choose(bars: first, to: bar(drag.location.x))
                    }
                    .onEnded { _ in from = nil })
        }
        .font(.system(size: 12, design: .monospaced))
        .foregroundStyle(Theme.faint)
        .clipped()
        .contentShape(Rectangle())
    }

    /// A section's name is where it starts.
    private func label(_ bar: Int) -> String {
        guard let section = model.sections.first(where: { $0.firstBar == bar }) else { return "\(bar)" }
        return "\(bar) · \(section.name)"
    }
}

/// The words on the timeline: Metal draws only rectangles.
private struct RecordingNames: View {
    var model: AppModel

    var body: some View {
        GeometryReader { space in
            let lane = Double(space.size.height) / Double(max(1, model.parts.count))
            let timeline = Timeline(width: Double(space.size.width), height: 0, start: model.viewStart)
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
                        // The name stays in view as its block goes out of it.
                        let left = max(0, timeline.x(ofBar: block.from))
                        let right = min(timeline.width, timeline.x(ofBar: block.to))
                        if left < right {
                            name(of: block, width: right - left, lane: lane)
                                .offset(x: left, y: top + Timeline.blockInset)
                        }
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
