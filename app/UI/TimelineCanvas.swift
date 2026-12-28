import AppKit
import QuartzCore
import SwiftUI
import TonewoodShell

/// The timeline's lanes, bars and playhead, drawn with Metal at the display's
/// full rate while playing and only on changes otherwise.
struct TimelineCanvas: NSViewRepresentable {
    var model: AppModel

    func makeNSView(context: Context) -> TimelineCanvasView {
        TimelineCanvasView(model: model)
    }

    func updateNSView(_ view: TimelineCanvasView, context: Context) {
        // Read here so that SwiftUI calls again when any of them changes.
        view.show(selected: model.selectedPart, playing: model.playing, at: model.position)
    }
}

final class TimelineCanvasView: NSView, @preconcurrency CAMetalDisplayLinkDelegate {
    private let model: AppModel
    private let renderer = TimelineRenderer()
    private let metalLayer = CAMetalLayer()
    private var link: CAMetalDisplayLink?
    private var selected = BandPart.vocals
    /// Frames still to draw before resting: a change must reach the screen.
    private var framesLeft = 0
    private var playing = false

    init(model: AppModel) {
        self.model = model
        super.init(frame: .zero)
        metalLayer.device = renderer?.device
        metalLayer.pixelFormat = TimelineRenderer.pixelFormat
        metalLayer.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        metalLayer.framebufferOnly = true
        wantsLayer = true
        setAccessibilityElement(false)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override func makeBackingLayer() -> CALayer { metalLayer }

    func show(selected: BandPart, playing: Bool, at position: SongPosition) {
        self.selected = selected
        self.playing = playing
        wake()
    }

    private func wake() {
        framesLeft = 3
        link?.isPaused = false
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        link?.invalidate()
        link = nil
        guard window != nil, renderer != nil else { return }
        let link = CAMetalDisplayLink(metalLayer: metalLayer)
        link.delegate = self
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        link.add(to: .main, forMode: .common)
        self.link = link
        resize()
    }

    override func setFrameSize(_ size: NSSize) {
        super.setFrameSize(size)
        resize()
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        resize()
    }

    private func resize() {
        let scale = window?.backingScaleFactor ?? 2
        metalLayer.contentsScale = scale
        metalLayer.drawableSize = CGSize(
            width: max(1, bounds.width * scale), height: max(1, bounds.height * scale))
        wake()
    }

    func metalDisplayLink(_ link: CAMetalDisplayLink, needsUpdate update: CAMetalDisplayLink.Update) {
        if !playing {
            framesLeft -= 1
            if framesLeft <= 0 { link.isPaused = true }
        }
        // Where the playhead will be when this frame is seen.
        let shown = UInt64(max(0, update.targetPresentationTimestamp) * 1e9)
        let timeline = Timeline(width: bounds.width, height: bounds.height)
        let quads = timeline.quads(beats: model.beats(at: shown), selected: selected)
        let size = SIMD2(Float(bounds.width), Float(bounds.height))
        guard let commands = renderer?.draw(quads, size: size, into: update.drawable.texture) else { return }
        commands.present(update.drawable)
        commands.commit()
    }
}
