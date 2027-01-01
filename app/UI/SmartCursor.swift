import AppKit
import SwiftUI
import TonewoodShell

/// The one cursor for the recordings on the timeline. What it does depends on
/// where it is: corners fade, edges trim, the middle line sets the volume, and
/// the rest moves.
struct SmartCursor: View {
    var model: AppModel
    var rows: [TimelineRow]
    /// Where the cursor is, and what is under it.
    @State private var place: CGPoint?
    @State private var under: Grip?
    /// The recording last pointed at, and how many were: the hint only shows
    /// for the first few.
    @State private var lastHinted: RecordingBlock.ID?
    @State private var hinted = 0
    @State private var dragged: Grip?

    private static let hints = 3

    var body: some View {
        GeometryReader { space in
            let timeline = Timeline(
                width: Double(space.size.width), height: Double(space.size.height), start: model.viewStart)
            ZStack(alignment: .topLeading) {
                Color.clear
                if let grip = model.held ?? under, let mark = timeline.mark(of: grip, in: rows) {
                    Theme.selected.opacity(0.9)
                        .frame(width: mark.width, height: mark.height)
                        .offset(x: mark.x, y: mark.y)
                }
                if let place, let text {
                    Text(text)
                        .font(.system(size: 12))
                        .foregroundStyle(Theme.text)
                        .fixedSize()
                        .padding(.horizontal, 7)
                        .padding(.vertical, 3)
                        .background(Theme.deep, in: RoundedRectangle(cornerRadius: 4))
                        .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(Theme.border))
                        // On the side with room for it.
                        .frame(width: 0, alignment: place.x > space.size.width - 260 ? .trailing : .leading)
                        .offset(
                            x: place.x + (place.x > space.size.width - 260 ? -14 : 14),
                            y: min(place.y + 16, space.size.height - 26))
                }
            }
            .contentShape(Rectangle())
            .onContinuousHover { phase in
                switch phase {
                case .active(let at): point(at, on: timeline)
                case .ended: leave()
                }
            }
            .gesture(
                DragGesture(minimumDistance: 3)
                    .onChanged { drag in self.drag(drag, on: timeline) }
                    .onEnded { _ in
                        dragged = nil
                        model.letGo()
                        // It may lie elsewhere now.
                        under = nil
                        NSCursor.arrow.set()
                    }
            )
            .simultaneousGesture(
                SpatialTapGesture().onEnded { tap in
                    if let row = rows.last(where: { $0.top <= Double(tap.location.y) }) {
                        model.selectedPart = row.part.id
                    }
                }
            )
            .contextMenu {
                if let grip = under, let place {
                    menu(for: grip.block, at: Double(place.x), on: timeline)
                }
            }
        }
        .clipped()
        .help(tooltip)
        // The names say what lies there, and Cmd+K does all of this.
        .accessibilityHidden(true)
    }

    private var text: String? {
        if let text = model.dragText { return text }
        guard model.held == nil, let under else { return nil }
        return under.block.problem ?? (hinted <= Self.hints ? under.hint : nil)
    }

    /// Takes over once the hint no longer shows by itself.
    private var tooltip: String {
        guard text == nil, model.held == nil, let under else { return "" }
        let more = under.handle == .move ? ". Right-click to split it, take it out or move it to a lane." : ""
        return "\(under.block.title): \(under.hint)\(more)"
    }

    private func point(_ at: CGPoint, on timeline: Timeline) {
        place = at
        guard model.held == nil else { return }
        let grip = model.grip(atX: Double(at.x), y: Double(at.y), on: timeline)
        if let grip, grip.block.id != lastHinted {
            lastHinted = grip.block.id
            hinted += 1
        }
        under = grip
        cursor(for: grip?.handle).set()
    }

    private func leave() {
        place = nil
        under = nil
        if model.held == nil { NSCursor.arrow.set() }
    }

    private func drag(_ drag: DragGesture.Value, on timeline: Timeline) {
        place = drag.location
        let start = (x: Double(drag.startLocation.x), y: Double(drag.startLocation.y))
        guard let grip = dragged ?? model.grip(atX: start.x, y: start.y, on: timeline) else { return }
        dragged = grip
        let end = (x: min(max(0, Double(drag.location.x)), timeline.width), y: Double(drag.location.y))
        model.drag(
            grip, from: start, to: end, on: timeline, freely: NSEvent.modifierFlags.contains(.option))
        (grip.handle == .move ? NSCursor.closedHand : cursor(for: grip.handle)).set()
    }

    private func cursor(for handle: Grip.Handle?) -> NSCursor {
        switch handle {
        case nil: .arrow
        case .move: .openHand
        case .start, .end: .resizeLeftRight
        case .fadeIn, .fadeOut: .crosshair
        case .level: .resizeUpDown
        }
    }

    @ViewBuilder private func menu(for block: RecordingBlock, at x: Double, on timeline: Timeline) -> some View {
        Button("Split \(block.title) Here") { model.split(block, atX: x, on: timeline) }
        Button("Take Out \(block.title)") { model.takeOut(block) }
        Divider()
        // One by one, as those that sound together are one block.
        ForEach(model.laneMoves(of: block)) { move in
            Menu("Move \(move.name) to a Lane") {
                if let part = model.parts.first(where: { $0.id == block.part }) {
                    ForEach(model.lanes(of: part).filter { $0.id != move.lane }) { lane in
                        Button("Move to \(lane.name)") { model.move(move, to: lane) }
                    }
                }
                Button("Move to a New Lane") { model.moveToNewLane(move) }
                if move.lane != nil {
                    Divider()
                    Button("Take It Out of Its Lane") { model.move(move, to: nil) }
                }
            }
        }
    }
}
