import AppKit
import SwiftUI
import TonewoodShell

/// Where each part stands, how loud it is, and how the song ends.
struct StageView: View {
    var model: AppModel

    var body: some View {
        VStack(spacing: 12) {
            GeometryReader { space in
                HStack(spacing: 12) {
                    Panel(title: "Stage") {
                        if model.song != nil { RoomPicker(model: model) }
                    } content: {
                        if model.song == nil {
                            NotBuiltYet(text: "Open a song to place its parts left to right and front to back.")
                        } else {
                            Floor(model: model).padding(10)
                        }
                    }
                    .frame(width: max(0, (space.size.width - 12) * 0.55))
                    Panel(title: "Levels") {
                    } content: {
                        if model.song == nil {
                            NotBuiltYet(text: "Open a song to set how loud its parts are.")
                        } else {
                            HStack(spacing: 6) {
                                ForEach(model.parts) { Fader(part: $0, model: model) }
                            }
                            .padding(10)
                        }
                    }
                }
            }
            if model.song != nil { FadeOut(model: model) }
        }
        .padding(12)
    }
}

private struct RoomPicker: View {
    var model: AppModel

    var body: some View {
        HStack(spacing: 8) {
            Text(model.hearsRoom ? "Drag a part, or use the arrow keys" : "Move a part back to hear the room")
                .font(.system(size: 12))
                .foregroundStyle(Theme.faint)
                .lineLimit(1)
            Picker("Room", selection: room) {
                ForEach(StudioRoom.allCases) { Text($0.title).tag(StudioRoom?.some($0)) }
                if model.room == nil { Text("Not known here").tag(StudioRoom?.none) }
            }
            .fixedSize()
            .font(.system(size: 13))
            .help("The room all parts share. The further back a part is, the more of it you hear.")
        }
    }

    private var room: Binding<StudioRoom?> {
        Binding { model.room } set: { if let room = $0 { model.setRoom(room) } }
    }
}

/// The parts on the stage, seen from above.
private struct Floor: View {
    var model: AppModel
    /// The part being dragged, and where it was when that began.
    @State private var held: BandPart?
    @FocusState private var focus: BandPart.ID?

    private static let space = "stage"
    private static let labelHeight = 20.0
    private static let labelFont = NSFont.systemFont(ofSize: 12, weight: .semibold)

    var body: some View {
        GeometryReader { space in
            let floor = StageFloor(width: Double(space.size.width), height: Double(space.size.height))
            let parts = model.parts
            let labels = floor.labels(of: parts, widths: parts.map(labelWidth), height: Self.labelHeight)
            ZStack(alignment: .topLeading) {
                words
                Canvas { context, _ in
                    for (part, label) in zip(parts, labels) where label.isFar {
                        let marker = floor.marker(of: part)
                        var line = Path()
                        line.move(to: CGPoint(x: marker.midX, y: marker.midY))
                        line.addLine(to: CGPoint(x: label.box.midX, y: label.box.midY))
                        context.stroke(line, with: .color(Theme.faint.opacity(0.7)), lineWidth: 1)
                    }
                }
                .accessibilityHidden(true)
                ForEach(Array(parts.enumerated()), id: \.element.id) { index, part in
                    marker(part, floor.marker(of: part), on: floor)
                        // On top, so that it can be taken hold of where several are.
                        .zIndex(part.id == model.part.id ? 1 : 0)
                    label(part, labels[index].box)
                        .gesture(drag(part, on: floor))
                        .zIndex(2)
                }
            }
            .coordinateSpace(name: Self.space)
        }
        .background(
            LinearGradient(colors: [Theme.deep, Theme.elevated.opacity(0.7)], startPoint: .top, endPoint: .bottom))
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Theme.border))
        .onChange(of: focus) { _, part in
            if let part { model.selectedPart = part }
        }
        .onDisappear(perform: letGo)
    }

    private var words: some View {
        ZStack {
            Text("Back: further into the room").frame(maxHeight: .infinity, alignment: .top)
            Text("Front: close").frame(maxHeight: .infinity, alignment: .bottom)
            Text("Left").frame(maxWidth: .infinity, alignment: .leading)
            Text("Right").frame(maxWidth: .infinity, alignment: .trailing)
        }
        .font(.system(size: 12))
        .foregroundStyle(Theme.faint)
        .padding(5)
        .accessibilityHidden(true)
    }

    private func marker(_ part: BandPart, _ box: StageFloor.Box, on floor: StageFloor) -> some View {
        Circle()
            .fill(part.tint)
            .overlay(Circle().strokeBorder(Theme.deep, lineWidth: 2))
            .opacity(part.isSilent ? 0.4 : 1)
            .overlay {
                if part.id == model.part.id { Circle().stroke(Theme.selected, lineWidth: 2).padding(-3) }
            }
            .contentShape(Circle())
            .frame(width: box.width, height: box.height)
            .focusable(interactions: .edit)
            .focusEffectDisabled()
            .focused($focus, equals: part.id)
            .onKeyPress(keys: [.leftArrow, .rightArrow, .upArrow, .downArrow]) { press in
                guard press.modifiers.isDisjoint(with: [.command, .option, .control]) else { return .ignored }
                model.move(part, step(for: press.key))
                return .handled
            }
            .gesture(drag(part, on: floor))
            .help(help(for: part))
            .accessibilityElement()
            .accessibilityLabel(part.name)
            .accessibilityValue("\(part.placeText), \(part.levelText)")
            .accessibilityAddTraits(part.id == model.part.id ? .isSelected : [])
            .accessibilityAction { select(part) }
            .accessibilityAction(named: "Move left") { model.move(part, .left) }
            .accessibilityAction(named: "Move right") { model.move(part, .right) }
            .accessibilityAction(named: "Move closer") { model.move(part, .closer) }
            .accessibilityAction(named: "Move further back") { model.move(part, .back) }
            .offset(x: box.x, y: box.y)
    }

    private func label(_ part: BandPart, _ box: StageFloor.Box) -> some View {
        HStack(spacing: 5) {
            Circle().fill(part.tint).frame(width: 8, height: 8)
            Text(title(of: part)).font(Font(Self.labelFont)).foregroundStyle(Theme.text).fixedSize()
        }
        .frame(width: box.width, height: box.height)
        .background(Theme.elevated, in: RoundedRectangle(cornerRadius: 4))
        .overlay(
            RoundedRectangle(cornerRadius: 4)
                .strokeBorder(part.id == model.part.id ? Theme.selected : Theme.border))
        .contentShape(Rectangle())
        .help(help(for: part))
        .offset(x: box.x, y: box.y)
        .accessibilityHidden(true)
    }

    private func help(for part: BandPart) -> String {
        "\(part.name): \(part.placeText), \(part.levelText). Drag it, or use the arrow keys, to move it."
    }

    private func title(of part: BandPart) -> String {
        part.name + (part.muted ? " (muted)" : part.silencedBySolo ? " (silent)" : "")
    }

    private func labelWidth(_ part: BandPart) -> Double {
        let text = (title(of: part) as NSString).size(withAttributes: [.font: Self.labelFont])
        return Double(text.width.rounded(.up)) + 8 + 5 + 14
    }

    private func step(for key: KeyEquivalent) -> StageStep {
        switch key {
        case .leftArrow: .left
        case .rightArrow: .right
        case .upArrow: .back
        default: .closer
        }
    }

    /// A click only selects.
    private func drag(_ part: BandPart, on floor: StageFloor) -> some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .named(Self.space))
            .onChanged { drag in
                let from: BandPart
                if let held, held.id == part.id {
                    from = held
                } else {
                    from = part
                    held = part
                    select(part)
                    model.holdLevel(true)
                }
                // Until it moves, it stays exactly where it was.
                guard drag.translation != .zero || part.pan != from.pan || part.distance != from.distance
                else { return }
                let by = floor.change(x: Double(drag.translation.width), y: Double(drag.translation.height))
                model.place(part, pan: from.pan + by.pan, distance: from.distance + by.distance)
            }
            .onEnded { _ in letGo() }
    }

    private func select(_ part: BandPart) {
        model.selectedPart = part.id
        focus = part.id
    }

    private func letGo() {
        guard held != nil else { return }
        held = nil
        model.holdLevel(false)
    }
}

/// A part's level, mute and solo: the same as in its header in Sculpt.
private struct Fader: View {
    var part: BandPart
    var model: AppModel

    var body: some View {
        VStack(spacing: 6) {
            Button {
                model.selectedPart = part.id
            } label: {
                VStack(spacing: 3) {
                    Text(part.name)
                        .font(.system(size: 13, weight: .semibold))
                        .multilineTextAlignment(.center)
                        .lineLimit(2)
                        .frame(height: 34)
                    Text(part.panText).font(.system(size: 12)).foregroundStyle(Theme.faint).lineLimit(1)
                }
                .frame(maxWidth: .infinity)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(model.part.id == part.id ? "\(part.name) is selected" : "Select \(part.name), here and in Sculpt")
            .accessibilityLabel(part.name)
            .accessibilityAddTraits(model.part.id == part.id ? .isSelected : [])
            // macOS has only level sliders, so this is one on its side.
            GeometryReader { space in
                Slider(value: level, in: BandPart.levels, onEditingChanged: { model.holdLevel($0) })
                    .tint(part.tint)
                    .frame(width: space.size.height)
                    .rotationEffect(.degrees(-90))
                    .frame(width: space.size.width, height: space.size.height)
                    .help(model.levelHelp(part))
                    .accessibilityLabel("\(part.name) level")
                    .accessibilityValue(part.levelText)
            }
            .opacity(part.isSilent ? 0.5 : 1)
            Text(part.levelText)
                .font(.system(size: 12))
                .monospacedDigit()
                .foregroundStyle(Theme.secondary)
                .lineLimit(1)
                .accessibilityHidden(true)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 4) { buttons }
                VStack(spacing: 4) { buttons }
            }
        }
        .padding(.horizontal, 4)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Theme.base, in: RoundedRectangle(cornerRadius: 6))
        .overlay(
            RoundedRectangle(cornerRadius: 6)
                .strokeBorder(model.part.id == part.id ? Theme.selected : Theme.border))
    }

    @ViewBuilder private var buttons: some View {
        Button("Mute") { model.setMuted(!part.muted, part) }
            .buttonStyle(MixButtonStyle(on: part.muted))
            .help(model.muteHelp(part))
            .accessibilityLabel("Mute \(part.name)")
            .accessibilityAddTraits(part.muted ? .isSelected : [])
        Button("Solo") { model.setSolo(!part.solo, part) }
            .buttonStyle(MixButtonStyle(on: part.solo))
            .help(model.soloHelp(part))
            .accessibilityLabel("Solo \(part.name)")
            .accessibilityAddTraits(part.solo ? .isSelected : [])
    }

    private var level: Binding<Double> {
        Binding {
            min(max(part.level, BandPart.levels.lowerBound), BandPart.levels.upperBound)
        } set: {
            model.moveLevel(of: part, to: $0)
        }
    }
}

/// The song fade-out, with a picture of it against the whole song.
private struct FadeOut: View {
    var model: AppModel

    /// What the picker can say.
    private enum Length: Hashable {
        case none, bars(Int), other
    }

    var body: some View {
        let fade = model.fade
        HStack(spacing: 12) {
            Text("Song fade-out").font(.system(size: 13, weight: .semibold))
            if model.sections.isEmpty {
                Text("Add a section in Write first: the fade ends where the last one does.")
                    .font(.system(size: 12))
                    .foregroundStyle(Theme.faint)
                Spacer()
            } else {
                Picker("Song fade-out", selection: length(fade)) {
                    Text("None").tag(Length.none)
                    ForEach(lengths(fade), id: \.self) { bars in
                        Text(bars == 1 ? "Last bar" : "Last \(bars) bars").tag(Length.bars(bars))
                    }
                    if fade != nil, fade?.bars == nil { Text("Its own").tag(Length.other) }
                }
                .labelsHidden()
                .fixedSize()
                .help("How much of the end of the song fades to silence")
                if let fade {
                    Picker("Shape", selection: Binding { fade.shape } set: { model.setFade(shape: $0) }) {
                        ForEach(SongFade.Shape.allCases) { Text($0.title).tag($0) }
                    }
                    .labelsHidden()
                    .fixedSize()
                    .help(fade.shape.help)
                    .accessibilityLabel("Shape of the fade-out")
                }
                picture(fade)
            }
        }
        .padding(.horizontal, 12)
        .frame(height: 48)
        .background(Theme.surface)
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Theme.border))
    }

    private func picture(_ fade: SongFade?) -> some View {
        let all = Double(max(1, model.sections.reduce(0) { $0 + $1.bars }))
        let part = min(1, Double(fade?.bars ?? 0) / all)
        return Canvas { context, size in
            let start = size.width * (1 - part)
            var path = Path()
            path.move(to: CGPoint(x: 0, y: size.height))
            path.addLine(to: CGPoint(x: 0, y: 1))
            path.addLine(to: CGPoint(x: start, y: 1))
            if let fade, part > 0 {
                for step in 1...40 {
                    let x = Double(step) / 40
                    path.addLine(
                        to: CGPoint(
                            x: start + (size.width - start) * x, y: size.height - (size.height - 1) * fade.shape.gain(at: x)))
                }
            } else {
                path.addLine(to: CGPoint(x: size.width, y: size.height))
            }
            context.fill(path, with: .color(Theme.text.opacity(0.16)))
        }
        .frame(height: 28)
        .frame(maxWidth: .infinity)
        .accessibilityHidden(true)
    }

    /// Those the song has room for, and the one it has.
    private func lengths(_ fade: SongFade?) -> [Int] {
        let all = model.sections.reduce(0) { $0 + $1.bars }
        let fitting = SongFade.lengths.filter { $0 <= all }
        return Set((fitting.isEmpty ? [all] : fitting) + [fade?.bars].compactMap { $0 }).sorted()
    }

    private func length(_ fade: SongFade?) -> Binding<Length> {
        Binding {
            guard let fade else { return .none }
            return fade.bars.map(Length.bars) ?? .other
        } set: {
            switch $0 {
            case .none: model.setFade(bars: nil)
            case .bars(let bars): model.setFade(bars: bars)
            case .other: break
            }
        }
    }
}
