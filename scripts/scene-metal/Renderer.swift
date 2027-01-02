// Project raw local vertices once into the global film. Compare hardware
// depth attachments and a separate compute pass using the same readback.
import Foundation
import Metal

private let shader = """
#include <metal_stdlib>
using namespace metal;
kernel void project(device const float3 *points [[buffer(0)]],
                    device float3 *film [[buffer(1)]],
                    constant float4 *camera [[buffer(2)]],
                    uint i [[thread_position_in_grid]]) {
    float3 v = points[i] - camera[0].xyz;
    float h = v.y * camera[0].w;
    float4 trig = camera[1]; // sin, cos for bearing and depression
    float r = v.x * trig.y + v.z * trig.x;
    float f = v.x * trig.x - v.z * trig.y;
    float2 pixel = camera[2].xy + camera[2].z * float2(r, -f * trig.z - h * trig.w);
    film[i] = float3(pixel, f * trig.w - h * trig.z);
}

struct Vertex {
    float4 position [[position]];
    float depth;
};
vertex Vertex clip(device const float3 *film [[buffer(0)]],
                   constant float4 &tile [[buffer(1)]],
                   constant float &scale [[buffer(2)]],
                   uint i [[vertex_id]]) {
    float3 p = film[i];
    float2 xy = (p.xy - tile.xy) / tile.zw * 2 - 1;
    return {float4(xy.x, -xy.y, 0.5 + p.z * scale, 1), p.z};
}
fragment float2 winner(Vertex v [[stage_in]], uint primitive [[primitive_id]]) {
    return float2(float(primitive + 1), v.depth);
}
"""

struct Render {
    let projected: [SIMD3<Float>]
    let winners: [SIMD2<Float>] // one-based primitive, signed depth in metres
    let silhouetteDifferences, interiorDifferences, allocatedBytes: Int
    let gpuMS, wallMS: Double
    let sampleDifferences: [[Int]]
}

enum Backend: String, CaseIterable {
    case raster, compute
}

func render(_ scene: Scene, device: MTLDevice, width: Int, height: Int, backend: Backend) throws -> Render {
    let start = ProcessInfo.processInfo.systemUptime
    let options = MTLCompileOptions()
    if backend == .compute { options.mathMode = .safe }
    let library = try device.makeLibrary(source: shader + (backend == .compute ? visibilityShader : ""), options: options)
    guard let queue = device.makeCommandQueue(), let kernel = library.makeFunction(name: backend == .raster ? "project" : "projectSplit")
    else { throw Failure("Metal projection unavailable.") }
    let compute = try device.makeComputePipelineState(function: kernel)
    let c = scene.camera
    let o = scene.origin
    // Extra unindexed test points measure projection error only. Neither
    // visibility backend uses them to select geometry, coverage or depth.
    let points = scene.vertices + scene.controls.map {
        SIMD3<Float>(Float($0.east_m - o.x), Float($0.height_m - o.z), Float(o.y - $0.north_m))
    }
    let size = points.count * MemoryLayout<SIMD3<Float>>.stride
    let indices = scene.indices
    guard let source = device.makeBuffer(bytes: points, length: size),
          let film = device.makeBuffer(length: size, options: .storageModeShared),
          let index = device.makeBuffer(bytes: indices, length: indices.count * 4),
          let command = queue.makeCommandBuffer(), let encoder = command.makeComputeCommandEncoder()
    else { throw Failure("Metal buffer allocation failed.") }

    var gpuMS = 0.0
    func finish(_ buffer: MTLCommandBuffer) throws {
        buffer.commit()
        buffer.waitUntilCompleted()
        if let error = buffer.error { throw error }
        try check(buffer.status == .completed, "Metal work interrupted.")
        gpuMS += (buffer.gpuEndTime - buffer.gpuStartTime) * 1000
    }
    let theta = c.heading_deg * .pi / 180
    let pitch = c.depression_deg * .pi / 180
    let uniforms: [SIMD4<Float>] = [
        SIMD4(Float(c.target_e_m - o.x), Float(c.target_h_m - o.z), Float(o.y - c.target_n_m), Float(c.exaggeration)),
        SIMD4(Float(sin(theta)), Float(cos(theta)), Float(sin(pitch)), Float(cos(pitch))),
        SIMD4(Float(scene.width) / 2, Float(scene.height) / 2, Float(Double(scene.width) / c.width_m), 0),
    ]
    encoder.setComputePipelineState(compute)
    encoder.setBuffer(source, offset: 0, index: 0)
    encoder.setBuffer(film, offset: 0, index: 1)
    let residual = backend == .compute ? device.makeBuffer(length: points.count * 8) : nil
    if backend == .compute {
        guard let residual else { throw Failure("Metal residual allocation failed.") }
        let matrix = splitMatrix(scene)
        encoder.setBytes(matrix, length: matrix.count * 16, index: 2)
        encoder.setBuffer(residual, offset: 0, index: 3)
    } else {
        encoder.setBytes(uniforms, length: uniforms.count * 16, index: 2)
    }
    encoder.dispatchThreads(MTLSize(width: points.count, height: 1, depth: 1),
                            threadsPerThreadgroup: MTLSize(width: compute.threadExecutionWidth, height: 1, depth: 1))
    encoder.endEncoding()
    try finish(command)
    let projected = Array(UnsafeBufferPointer(start: film.contents().assumingMemoryBound(to: SIMD3<Float>.self),
                                              count: points.count))
    try check(projected.allSatisfy { $0.x.isFinite && $0.y.isFinite && $0.z.isFinite }, "Nonfinite GPU projection.")
    var pixels = [SIMD2<Float>](repeating: .zero, count: width * height)
    let draw: (MTLCommandBuffer, Int, Int, Int, Int) throws -> Void
    let bytes: Int
    if let residual {
        let stage = try Visibility(device: device, library: library, projected: projected, scene: scene,
                                   width: width, height: height)
        bytes = stage.bytes + residual.allocatedSize
        draw = { cmd, x, y, w, h in
            try stage.encode(cmd, x, y, w, h, film, residual, index)
            try finish(cmd)
            pixels.withUnsafeMutableBytes { bytes in
                bytes.copyMemory(from: UnsafeRawBufferPointer(start: stage.output.contents(), count: bytes.count))
            }
        }
    } else {
        let pipeline = MTLRenderPipelineDescriptor()
        pipeline.vertexFunction = library.makeFunction(name: "clip")
        pipeline.fragmentFunction = library.makeFunction(name: "winner")
        pipeline.colorAttachments[0].pixelFormat = .rg32Float
        pipeline.depthAttachmentPixelFormat = .depth32Float
        let raster = try device.makeRenderPipelineState(descriptor: pipeline)
        let depth = MTLDepthStencilDescriptor()
        depth.depthCompareFunction = .less
        depth.isDepthWriteEnabled = true

        let extent = projected.prefix(scene.vertices.count).reduce(Float.zero) { max($0, abs($1.z)) }
        var scale = 0.49 / max(1, extent)

        func texture(_ format: MTLPixelFormat, _ storage: MTLStorageMode) -> MTLTexture? {
            let desc = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: format, width: width, height: height, mipmapped: false)
            desc.usage = .renderTarget
            desc.storageMode = storage
            return device.makeTexture(descriptor: desc)
        }
        guard let test = device.makeDepthStencilState(descriptor: depth),
              let result = texture(.rg32Float, .shared), let z = texture(.depth32Float, .private)
        else { throw Failure("Metal render target allocation failed.") }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = result
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].clearColor = MTLClearColorMake(0, 0, 0, 0)
        pass.colorAttachments[0].storeAction = .store
        pass.depthAttachment.texture = z
        pass.depthAttachment.loadAction = .clear
        pass.depthAttachment.clearDepth = 1
        pass.depthAttachment.storeAction = .dontCare
        bytes = result.allocatedSize + z.allocatedSize
        draw = { cmd, x, y, w, h in
            guard let draw = cmd.makeRenderCommandEncoder(descriptor: pass)
            else { throw Failure("Metal rasterization unavailable.") }
            var tile = SIMD4<Float>(Float(x), Float(y), Float(width), Float(height))
            draw.setRenderPipelineState(raster)
            draw.setDepthStencilState(test)
            draw.setVertexBuffer(film, offset: 0, index: 0)
            draw.setVertexBytes(&tile, length: 16, index: 1)
            draw.setVertexBytes(&scale, length: 4, index: 2)
            draw.drawIndexedPrimitives(type: .triangle, indexCount: indices.count, indexType: .uint32,
                                       indexBuffer: index, indexBufferOffset: 0)
            draw.endEncoding()
            try finish(cmd)
            pixels.withUnsafeMutableBytes {
                if let base = $0.baseAddress {
                    result.getBytes(base, bytesPerRow: width * 8, from: MTLRegionMake2D(0, 0, w, h), mipmapLevel: 0)
                }
            }
        }
    }
    var samples = [[Int]]()
    var winners = [SIMD2<Float>](repeating: .zero, count: scene.controls.count)
    var differences = 0, interior = 0
    for y in stride(from: 0, to: scene.height, by: height) {
        for x in stride(from: 0, to: scene.width, by: width) {
            try autoreleasepool {
                guard let cmd = queue.makeCommandBuffer() else { throw Failure("Metal unavailable.") }
                let w = min(width, scene.width - x), h = min(height, scene.height - y)
                try draw(cmd, x, y, w, h)
                for (i, p) in scene.controls.enumerated() where (x..<x+w).contains(p.x) && (y..<y+h).contains(p.y) {
                    winners[i] = pixels[(p.y-y) * width + p.x-x]
                }
                for row in 0..<h {
                    for col in 0..<w {
                        let painted = scene.proofAlpha[(y + row) * scene.width + x + col] != 0
                        guard (pixels[row * width + col].x != 0) != painted else { continue }
                        differences += 1
                        // A top-left edge convention can affect the boundary.
                        // Report holes and coverage away from that boundary separately.
                        let px = x + col, py = y + row
                        if samples.count < 8 { samples.append([px, py, painted ? 1 : 0]) }
                        let edge = (max(0, py - 1)...min(py + 1, scene.height - 1)).contains { sy in
                            (max(0, px - 1)...min(px + 1, scene.width - 1)).contains { sx in
                                (scene.proofAlpha[sy * scene.width + sx] != 0) != painted
                            }
                        }
                        if !edge { interior += 1 }
                    }
                }
            }
        }
    }
    return Render(projected: projected, winners: winners, silhouetteDifferences: differences, interiorDifferences: interior,
                  allocatedBytes: source.allocatedSize + index.allocatedSize + film.allocatedSize + bytes,
                  gpuMS: gpuMS, wallMS: (ProcessInfo.processInfo.systemUptime - start) * 1000, sampleDifferences: samples)
}
