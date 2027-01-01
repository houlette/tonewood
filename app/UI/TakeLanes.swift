import SwiftUI
import TonewoodShell

/// Every take of the selected part under the timeline, in line with its bars.
/// Dragging across one has it heard there instead of what was.
struct TakeLanes: View {
    var model: AppModel
    var headerWidth: Double

    private static let laneHeight = 46.0

    var body: some View {
        ScrollView {
            LazyVStack(spacing: 0) {
                ForEach(model.takes) { lane in
                    HStack(spacing: 0) {
                        header(of: lane).frame(width: headerWidth)
                        TakeLaneView(model: model, lane: lane)
                    }
                    .frame(height: Self.laneHeight)
                }
            }
        }
        // One that takes up room would put the lanes out of line.
        .scrollIndicators(.hidden)
    }

    private func header(of lane: TakeLane) -> some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(lane.name).font(.system(size: 13, weight: .semibold))
                if let problem = lane.blocks.first?.problem {
                    Text("▲ Can't be played").foregroundStyle(Theme.amber).help(problem)
                } else {
                    Text(lane.inLane.map { "In \($0)" } ?? (lane.isUsed ? "In the song" : "Set aside")).foregroundStyle(Theme.faint)
                }
            }
            .font(.system(size: 12))
            .lineLimit(1)
            Spacer(minLength: 0)
            Button(model.stretch == nil ? "Use all" : "Use here") { model.choose(take: lane.id) }
                .buttonStyle(ShellButtonStyle())
                .disabled(model.recording != .off || lane.inLane != nil)
                .help(
                    lane.inLane.map { "\(lane.name) is in the lane \($0). Take it out of the lane to use bits of it." }
                        ?? model.unlessRecording(
                        "Hear \(lane.name) \(model.stretchName.map { "in \($0)" } ?? "wherever it was played")"))
                .accessibilityLabel("Use \(lane.name) \(model.stretchName.map { "in \($0)" } ?? "")")
        }
        .padding(.horizontal, 12)
    }
}

/// One take where it was played, dimmed where another is heard.
private struct TakeLaneView: View {
    var model: AppModel
    var lane: TakeLane
    /// Where a drag across it began and is, in bars.
    @State private var swipe: (from: Double, to: Double)?

    var body: some View {
        GeometryReader { space in
            let timeline = Timeline(
                width: Double(space.size.width), height: Double(space.size.height), start: model.viewStart)
            ZStack(alignment: .topLeading) {
                outline(on: timeline)
                if lane.blocks.isEmpty {
                    Text("Played in other bars")
                        .font(.system(size: 12))
                        .foregroundStyle(Theme.faint)
                        .padding(.leading, 12)
                        .frame(height: space.size.height)
                }
                if let swipe {
                    let left = timeline.x(ofBar: model.beat(near: min(swipe.from, swipe.to)))
                    let right = timeline.x(ofBar: model.beat(near: max(swipe.from, swipe.to)))
                    Rectangle()
                        .fill(Theme.selected.opacity(0.25))
                        .overlay(Rectangle().strokeBorder(Theme.selected))
                        .frame(width: max(0, right - left), height: space.size.height)
                        .offset(x: left)
                }
            }
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 4)
                    .onChanged { drag in
                        guard model.recording == .off else { return swipe = nil }
                        // Where it began stays, even if the song scrolls on.
                        let from = swipe?.from ?? timeline.bar(atX: drag.startLocation.x)
                        swipe = (from, timeline.bar(atX: drag.location.x))
                    }
                    .onEnded { _ in
                        if let swipe { model.choose(take: lane.id, from: swipe.from, to: swipe.to) }
                        swipe = nil
                    })
        }
        .clipped()
        .help(model.unlessRecording("Drag across the best bits of \(lane.name) to use them"))
        .accessibilityHidden(true)
    }

    private func outline(on timeline: Timeline) -> some View {
        // Read here so that it is drawn again when more has been read.
        _ = model.outlinesRead
        let quads = model.outline(of: lane, on: timeline)
        return Canvas { context, _ in
            for quad in quads { context.draw(quad) }
            // What is not heard, between and around what is.
            var from = 0.0
            let heard = lane.heard.map { (timeline.x(ofBar: $0.lowerBound), timeline.x(ofBar: $0.upperBound)) }
            for (start, end) in heard + [(timeline.width, timeline.width)] {
                if start > from {
                    let rest = CGRect(x: from, y: 0, width: start - from, height: timeline.height)
                    context.fill(Path(rest), with: .color(Theme.surface.opacity(0.65)))
                }
                from = max(from, end)
            }
        }
    }
}

extension GraphicsContext {
    fileprivate func draw(_ quad: Quad) {
        let (frame, color) = (quad.frame, quad.color)
        let (radius, edge) = (CGFloat(quad.shape.x), CGFloat(quad.shape.y))
        let shading = Shading.color(
            Color(
                .sRGB, red: Double(color.x), green: Double(color.y), blue: Double(color.z),
                opacity: Double(color.w)))
        let rect = CGRect(
            x: CGFloat(frame.x), y: CGFloat(frame.y), width: CGFloat(frame.z), height: CGFloat(frame.w))
        guard edge > 0 else {
            return fill(radius > 0 ? Path(roundedRect: rect, cornerRadius: radius) : Path(rect), with: shading)
        }
        // Drawn inside the rectangle, as Metal does.
        let inner = rect.insetBy(dx: edge / 2, dy: edge / 2)
        stroke(
            Path(roundedRect: inner, cornerRadius: max(0, radius - edge / 2)), with: shading, lineWidth: edge)
    }
}

/// The chosen bars over the lanes or the ruler.
struct ChosenBars: View {
    var model: AppModel

    var body: some View {
        GeometryReader { space in
            if let stretch = model.stretch {
                let timeline = Timeline(width: Double(space.size.width), height: 0, start: model.viewStart)
                let left = timeline.x(ofBar: Double(stretch.lowerBound - 1))
                let right = timeline.x(ofBar: Double(stretch.upperBound))
                Theme.selected.opacity(0.14)
                    .overlay(alignment: .leading) { Theme.selected.frame(width: 1) }
                    .overlay(alignment: .trailing) { Theme.selected.frame(width: 1) }
                    .frame(width: max(0, right - left), height: space.size.height)
                    .offset(x: left)
            }
        }
        .clipped()
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}
