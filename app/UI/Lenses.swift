import SwiftUI
import TonewoodShell

/// Read from eight feet away: nothing here is smaller than 56 points.
struct TrackView: View {
    var model: AppModel

    var body: some View {
        HStack(spacing: 24) {
            LevelBar(level: model.recordsNotes ? InputLevel() : model.level)
            VStack(alignment: .leading) {
                banner
                if let prompt = model.prompt, !isCounting {
                    Teleprompter(prompt: prompt, capo: model.capo)
                } else {
                    Spacer()
                    Text(middle)
                        .font(.system(size: isCounting ? 360 : 220, weight: .bold))
                        .monospacedDigit()
                        .frame(maxWidth: .infinity, alignment: isCounting ? .center : .leading)
                    Spacer()
                }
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
            LevelBar(level: model.recordsNotes ? InputLevel() : model.level)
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
            // The words take the place it has without any.
            if model.prompt != nil, !isCounting {
                Text("Bar \(model.position.bar)")
                    .font(.system(size: 72, weight: .bold))
                    .monospacedDigit()
                    .layoutPriority(1)
            }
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
        case .on: model.punchTitle ?? model.liveTitle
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
        if model.recordsNotes { return model.takeName + bars }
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

    private var warns: Bool {
        // No input is recorded then.
        if model.recordsNotes { return false }
        // Before a take, quiet may only mean that nobody plays yet.
        return model.level.verdict == .tooLoud || model.level.verdict == .tooQuiet && model.isLive
    }

    private var verdict: String {
        if model.isReady, model.recordsNotes { return "Play your keyboard" }
        return (warns ? "▲ " : "") + (model.isReady ? model.level.verdict.title : "No signal")
    }
}

/// The inputs chosen for recording. The words beside it say the same.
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
        GeometryReader { panels(tight: $0.size.height < Self.roomForTone) }
    }

    /// With an instrument to adjust, less than this is too little for the Tone
    /// Strip as well: the parts could not be read.
    private static let roomForTone = 544.0

    private func panels(tight: Bool) -> some View {
        VStack(spacing: 12) {
            timeline.frame(minHeight: timelineHeight).layoutPriority(1)
            Panel(title: model.part.name) {
                if model.editor == .instrument {
                    InstrumentChoice(model: model)
                } else if !model.takes.isEmpty {
                    Text(model.takesFolded ? model.takeCount : "Drag across a take to use it there")
                        .font(.system(size: 12))
                        .foregroundStyle(Theme.faint)
                    Button(model.takesFolded ? "▴ Unfold" : "▾ Fold") { model.takesFolded.toggle() }
                        .buttonStyle(ShellButtonStyle())
                        .help(model.takesFolded ? "Show the takes" : "Hide the takes")
                        .accessibilityLabel(model.takesFolded ? "Unfold takes" : "Fold takes")
                }
                EditorChoice(model: model)
            } content: {
                if model.editor == .instrument {
                    InstrumentEditor(model: model)
                } else if takesHidden {
                    EmptyView()
                } else if model.takes.isEmpty {
                    NotBuiltYet(text: "Nothing is recorded for \(model.part.name) yet. Its takes will be here.")
                } else {
                    TakeLanes(model: model, headerWidth: Self.headerWidth)
                }
            }
            .frame(minHeight: panelHeights.lowerBound, maxHeight: panelHeights.upperBound)
            if !tight || model.editor != .instrument { ToneStrip(model: model) }
        }
        .padding(12)
    }

    private var takesHidden: Bool { model.editor == .takes && model.takesFolded && !model.takes.isEmpty }

    /// The least it needs. The keys at the bottom of the window take their room
    /// from it, unless the Tone Strip makes way.
    private var timelineHeight: CGFloat {
        if model.editor == .instrument { return 186 }
        return model.typedKeys == nil ? 260 : 260 - TypedKeysStrip.height
    }

    private var panelHeights: ClosedRange<CGFloat> {
        // With the timeline at its least, the smallest window has room for this.
        if model.editor == .instrument { return 160...160 }
        return takesHidden ? 45...45 : 110...230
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
            GeometryReader { space in
                rows(available: Double(space.size.height))
            }
        }
        .background(Theme.surface)
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Theme.border))
    }
}

extension SculptView {
    /// The parts, and under those that are open their lanes. They scroll once
    /// they are too many to show.
    private func rows(available: Double) -> some View {
        let rows = model.rows(available: available)
        let height = model.height(available: available)
        return ScrollViewReader { scroll in
            ScrollView(.vertical) {
                HStack(spacing: 0) {
                    VStack(spacing: 0) {
                        ForEach(rows) { row in
                            header(of: row).frame(height: row.height)
                        }
                    }
                    .frame(width: Self.headerWidth)
                    TimelineCanvas(model: model)
                        .overlay { ChosenBars(model: model) }
                        .overlay { RecordingNames(model: model, rows: rows) }
                        .overlay { SmartCursor(model: model, rows: rows) }
                        .overlay(alignment: .topLeading) {
                            ForEach(rows.filter { $0.id == .tools($0.part.id) }) { row in
                                PairBlend(part: row.part, model: model)
                                    .frame(height: row.height)
                                    .offset(y: row.top)
                            }
                        }
                }
                .frame(height: height)
            }
            // One that takes up room would put the bars out of line.
            .scrollIndicators(.hidden)
            .scrollDisabled(height <= available)
            .onChange(of: model.openParts) { old, new in
                // All of what was opened, or as much as there is room for.
                guard let part = new.subtracting(old).first else { return }
                withAnimation { scroll.scrollTo(TimelineRow.ID.tools(part)) }
            }
        }
    }

    @ViewBuilder private func header(of row: TimelineRow) -> some View {
        switch row.id {
        case .part: PartHeader(part: row.part, model: model)
        case .lane:
            if let lane = row.lane { LaneHeader(lane: lane, part: row.part, model: model) }
        case .loose: LooseHeader(part: row.part)
        case .tools: LaneAdder(part: row.part, model: model)
        }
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
    var rows: [TimelineRow]

    private var parts: [TimelineRow] { rows.filter { $0.id == .part($0.part.id) } }

    /// The lanes of open parts have no names on them, only beside them.
    private func inPart(_ block: RecordingBlock, _ row: TimelineRow) -> Bool {
        block.part == row.part.id && !block.isInLane
    }

    var body: some View {
        GeometryReader { space in
            let timeline = Timeline(width: Double(space.size.width), height: 0, start: model.viewStart)
            ZStack(alignment: .topLeading) {
                ForEach(parts) { row in
                    let (part, top, lane) = (row.part, row.top, row.height)
                    if model.song != nil, !model.hasRecordings(part) {
                        Text("Nothing recorded yet")
                            .font(.system(size: 12))
                            .foregroundStyle(Theme.faint)
                            .padding(.leading, 12)
                            .frame(height: lane)
                            .offset(y: top)
                    }
                    if let state = part.soloOrMute {
                        Text(state)
                            .font(.system(size: 12))
                            .foregroundStyle(Theme.text)
                            .padding(.horizontal, 6)
                            .background(Theme.deep, in: RoundedRectangle(cornerRadius: 4))
                            .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(Theme.border))
                            .padding(.trailing, 8)
                            .padding(.bottom, 5)
                            .frame(width: timeline.width, height: lane, alignment: .bottomTrailing)
                            .offset(y: top)
                            .allowsHitTesting(false)
                            .accessibilityLabel("\(part.name): \(state)")
                            .zIndex(1)
                    }
                    ForEach(model.recordings.filter { inPart($0, row) }) { block in
                        // The name stays in view as its block goes out of it.
                        let left = max(0, timeline.x(ofBar: block.from))
                        let right = min(timeline.width, timeline.x(ofBar: block.to))
                        if left < right {
                            name(of: block, width: right - left, lane: lane)
                                .offset(x: left, y: top + Timeline.blockInset)
                        }
                    }
                    ForEach(model.playedNotes.filter { $0.part == part.id && !$0.isInLane }) { block in
                        let left = max(0, timeline.x(ofBar: block.from))
                        let right = min(timeline.width, timeline.x(ofBar: block.to))
                        if left < right {
                            Text("Notes")
                                .font(.system(size: 12, weight: .semibold))
                                .foregroundStyle(Theme.text)
                                .lineLimit(1)
                                .padding(.horizontal, 7)
                                .padding(.bottom, Timeline.blockInset + 1)
                                .frame(width: right - left, height: lane, alignment: .bottomLeading)
                                .clipped()
                                .offset(x: left, y: top)
                                .allowsHitTesting(false)
                                .accessibilityLabel("Notes played on \(part.name)")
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
            .frame(height: max(Timeline.nameHeight, lane - 2 * Timeline.blockInset), alignment: .top)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(block.problem ?? block.title)
    }
}

/// A part's name over its mute, solo and level, which show when they are of use.
private struct PartHeader: View {
    var part: BandPart
    var model: AppModel
    @State private var hovered = false
    @FocusState private var focus: Control?

    private enum Control { case mute, solo, level }

    /// Less has no room for the controls below the name.
    private static let roomForTwoLines = 38.0

    private var selected: Bool { model.part.id == part.id }

    private var showsControls: Bool {
        hovered || focus != nil || selected || part.muted || part.solo
    }

    var body: some View {
        GeometryReader { space in
            let twoLines = space.size.height >= Self.roomForTwoLines
            let layout = twoLines ? AnyLayout(VStackLayout(alignment: .leading, spacing: 1)) : AnyLayout(HStackLayout())
            ZStack(alignment: .leading) {
                // Under the controls, so that the rest of the header selects.
                Button {
                    model.selectedPart = part.id
                } label: {
                    Color.clear.contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(
                    selected
                        ? "\(part.name) is selected: its takes and tone are below"
                        : "Select \(part.name), to see its takes and shape its tone")
                .accessibilityLabel(part.name)
                .accessibilityAddTraits(selected ? .isSelected : [])
                layout {
                    HStack(spacing: 6) {
                        name.allowsHitTesting(false).accessibilityHidden(true)
                        if model.song != nil { lanes }
                    }
                    if model.song != nil {
                        // Only unseen, so that the keyboard and VoiceOver get to them.
                        controls(withLevel: twoLines).opacity(showsControls ? 1 : 0)
                    }
                }
                .padding(.leading, 13)
                .padding(.trailing, 8)
            }
        }
        .background(selected ? Theme.selected.opacity(0.12) : .clear)
        .overlay(alignment: .leading) {
            (selected ? Theme.selected : .clear).frame(width: 3)
        }
        .overlay(alignment: .bottom) { Theme.border.opacity(0.6).frame(height: 1) }
        .onHover { hovered = $0 }
    }

    private var name: some View {
        HStack(spacing: 6) {
            Circle().fill(part.tint).frame(width: 9, height: 9)
            Text(part.name).font(.system(size: 13, weight: .semibold)).lineLimit(1)
            Spacer(minLength: 0)
        }
    }

    private var lanes: some View {
        let (open, count) = (model.showsLanes(of: part), model.lanes(of: part).count)
        return Button("\(open ? "▾" : "▸")\(count > 0 ? " \(count)" : "")") { model.toggleLanes(of: part) }
            .buttonStyle(.plain)
            .font(.system(size: 12))
            .monospacedDigit()
            .foregroundStyle(Theme.faint)
            .frame(minWidth: 22, minHeight: 17, alignment: .trailing)
            .contentShape(Rectangle())
            .help(
                open
                    ? "Hide the lanes of \(part.name)"
                    : count > 0
                        ? "Show the \(count) lane\(count == 1 ? "" : "s") of \(part.name)"
                        : "Give \(part.name) lanes, for its voices or microphones")
            .accessibilityLabel("\(open ? "Hide" : "Show") the lanes of \(part.name)")
    }

    private func controls(withLevel: Bool) -> some View {
        HStack(spacing: 5) {
            Button("Mute") { model.setMuted(!part.muted, part) }
                .buttonStyle(MixButtonStyle(on: part.muted))
                .focused($focus, equals: .mute)
                .help(model.muteHelp(part))
                .accessibilityLabel("Mute \(part.name)")
                .accessibilityAddTraits(part.muted ? .isSelected : [])
            Button("Solo") { model.setSolo(!part.solo, part) }
                .buttonStyle(MixButtonStyle(on: part.solo))
                .focused($focus, equals: .solo)
                .help(model.soloHelp(part))
                .accessibilityLabel("Solo \(part.name)")
                .accessibilityAddTraits(part.solo ? .isSelected : [])
            if withLevel {
                Slider(value: level, in: BandPart.levels, onEditingChanged: { model.holdLevel($0) })
                    .controlSize(.mini)
                    .focused($focus, equals: .level)
                    .help(model.levelHelp(part))
                    .accessibilityLabel("\(part.name) level")
                    .accessibilityValue(part.levelText)
                Text(part.levelText)
                    .font(.system(size: 12))
                    .monospacedDigit()
                    .foregroundStyle(Theme.secondary)
                    .lineLimit(1)
                    .fixedSize()
                    .frame(width: 58, alignment: .trailing)
                    .accessibilityHidden(true)
            }
        }
    }

    private var level: Binding<Double> {
        Binding {
            min(max(part.level, BandPart.levels.lowerBound), BandPart.levels.upperBound)
        } set: {
            model.moveLevel(of: part, to: $0)
        }
    }
}

/// Mute and Solo: light when on, as orange means selected and amber a warning.
struct MixButtonStyle: ButtonStyle {
    var on: Bool

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 12, weight: on ? .bold : .regular))
            .fixedSize()
            .padding(.horizontal, 6)
            .frame(height: 19)
            .foregroundStyle(on ? Theme.deep : Theme.text)
            .background(on ? Theme.text : Theme.elevated, in: shape)
            .overlay(shape.strokeBorder(on ? Theme.text : Theme.border))
            .contentShape(shape)
            .opacity(configuration.isPressed ? 0.7 : 1)
    }

    private var shape: RoundedRectangle { RoundedRectangle(cornerRadius: 4) }
}
