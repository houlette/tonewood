import Metal
import TonewoodShell
import simd

/// Draws rectangles with Metal, also with round corners.
@MainActor
final class TimelineRenderer {
    static let pixelFormat = MTLPixelFormat.bgra8Unorm

    let device: MTLDevice
    private let queue: MTLCommandQueue
    private let pipeline: MTLRenderPipelineState

    /// Compiled when the app starts: only Xcode, not `swift build`, compiles
    /// .metal files.
    private static let shaders = """
        #include <metal_stdlib>
        using namespace metal;

        struct Quad { float4 frame; float4 color; float2 shape; };
        struct Corner {
            float4 position [[position]];
            float4 color;
            // In points from the middle of the quad.
            float2 at;
            float2 half_size [[flat]];
            float2 shape [[flat]];
        };

        vertex Corner corner(uint vertexID [[vertex_id]], uint instance [[instance_id]],
                             constant Quad *quads [[buffer(0)]],
                             constant float2 &size [[buffer(1)]]) {
            Quad quad = quads[instance];
            float2 side = float2(vertexID & 1, vertexID >> 1);
            float2 at = quad.frame.xy + side * quad.frame.zw;
            float2 clip = at / size * float2(2, -2) + float2(-1, 1);
            return { float4(clip, 0, 1), float4(quad.color.rgb * quad.color.a, quad.color.a),
                     (side - 0.5) * quad.frame.zw, quad.frame.zw / 2, quad.shape };
        }

        fragment float4 fill(Corner in [[stage_in]]) {
            float pixel = dfdx(in.at.x);
            float radius = in.shape.x;
            float edge = in.shape.y;
            if (radius == 0 && edge == 0) { return in.color; }
            // How far outside the outline this is, and so how much of the pixel is inside.
            float2 corner = abs(in.at) - in.half_size + radius;
            float outside = length(max(corner, 0)) + min(max(corner.x, corner.y), 0.0) - radius;
            float covered = saturate(0.5 - outside / pixel);
            if (edge > 0) { covered -= saturate(0.5 - (outside + edge) / pixel); }
            return in.color * covered;
        }
        """

    init?(device: MTLDevice? = MTLCreateSystemDefaultDevice()) {
        guard let device, let queue = device.makeCommandQueue(),
            let library = try? device.makeLibrary(source: Self.shaders, options: nil)
        else { return nil }
        let pipeline = MTLRenderPipelineDescriptor()
        pipeline.vertexFunction = library.makeFunction(name: "corner")
        pipeline.fragmentFunction = library.makeFunction(name: "fill")
        let color = pipeline.colorAttachments[0]!
        color.pixelFormat = Self.pixelFormat
        color.isBlendingEnabled = true
        color.sourceRGBBlendFactor = .one
        color.sourceAlphaBlendFactor = .one
        color.destinationRGBBlendFactor = .oneMinusSourceAlpha
        color.destinationAlphaBlendFactor = .oneMinusSourceAlpha
        guard let state = try? device.makeRenderPipelineState(descriptor: pipeline) else { return nil }
        self.device = device
        self.queue = queue
        self.pipeline = state
    }

    /// Fills `texture` with `quads`, laid out for `size` in points. The caller
    /// commits what is returned.
    func draw(_ quads: [Quad], size: SIMD2<Float>, into texture: MTLTexture) -> MTLCommandBuffer? {
        let pass = MTLRenderPassDescriptor()
        let target = pass.colorAttachments[0]!
        target.texture = texture
        target.loadAction = .clear
        target.storeAction = .store
        let background = rgba(0x181512, 1)
        target.clearColor = MTLClearColor(
            red: Double(background.x), green: Double(background.y), blue: Double(background.z), alpha: 1)
        guard let commands = queue.makeCommandBuffer(),
            let encoder = commands.makeRenderCommandEncoder(descriptor: pass)
        else { return nil }
        if !quads.isEmpty,
            let buffer = device.makeBuffer(
                bytes: quads, length: quads.count * MemoryLayout<Quad>.stride, options: .storageModeShared)
        {
            var size = size
            encoder.setRenderPipelineState(pipeline)
            encoder.setVertexBuffer(buffer, offset: 0, index: 0)
            encoder.setVertexBytes(&size, length: MemoryLayout<SIMD2<Float>>.stride, index: 1)
            encoder.drawPrimitives(
                type: .triangleStrip, vertexStart: 0, vertexCount: 4, instanceCount: quads.count)
        }
        encoder.endEncoding()
        return commands
    }
}
