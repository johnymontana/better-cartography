// Experimental compute alternative to the fixed-function rasterizer.
// The CPU bins conservatively. Projection, coverage, signed-depth
// interpolation and the nearest-visible triangle are all evaluated on Metal.
import Foundation
import Metal
import simd

// Represent each coefficient by its nearest Float and the remaining part.
// Subtract the local origin before rounding. The camera and every projected
// height have the same pivot, so it cancels in this affine transformation.
func splitMatrix(_ scene: Scene) -> [SIMD4<Float>] {
    let c = scene.camera, origin = scene.origin
    let t = c.heading_deg * .pi / 180, d = c.depression_deg * .pi / 180
    let target = Point(c.target_e_m - origin.x, c.target_h_m - origin.z, origin.y - c.target_n_m)
    let k = Double(scene.width) / c.width_m
    let right = Point(cos(t), 0, sin(t))
    let forward = Point(sin(t), 0, -cos(t))
    let up = Point(0, c.exaggeration, 0)
    let rows = [right * k, -(forward * sin(d) + up * cos(d)) * k, forward * cos(d) - up * sin(d)]
    let middle = Point(Double(scene.width) / 2, Double(scene.height) / 2, 0)
    var result = [SIMD4<Float>]()
    for (i, row) in rows.enumerated() {
        let coefficients = SIMD4<Double>(row, middle[i] - dot(row, target))
        let high = SIMD4<Float>(coefficients)
        result.append(high)
        result.append(SIMD4<Float>(coefficients - SIMD4<Double>(high)))
    }
    return result
}

let visibilityShader = """

// Requires safe math. Preserve product and sum residuals through the
// global film translation. Round only after subtracting a pixel centre.
float2 transform(float3 p, float4 high, float4 low) {
    float sum = high.w;
    float error = low.w;
    for (uint i = 0; i < 3; i++) {
        float product = p[i] * high[i];
        float next = sum + product;
        float added = next - sum;
        error += fma(p[i], high[i], -product) + p[i] * low[i];
        error += (sum - (next - added)) + (product - added);
        sum = next;
    }
    float result = sum + error;
    return float2(result, (sum - result) + error);
}
kernel void projectSplit(device const float3 *points [[buffer(0)]],
                         device float3 *film [[buffer(1)]],
                         constant float4 *m [[buffer(2)]],
                         device float2 *low [[buffer(3)]],
                         uint i [[thread_position_in_grid]]) {
    float2 x = transform(points[i], m[0], m[1]);
    float2 y = transform(points[i], m[2], m[3]);
    film[i] = float3(x.x, y.x, transform(points[i], m[4], m[5]).x);
    low[i] = float2(x.y, y.y);
}

float edge(float2 a, float2 b) { return a.x * b.y - a.y * b.x; }
kernel void visible(device const float3 *film [[buffer(0)]],
                    device const float2 *low [[buffer(1)]],
                    device const uint *indices [[buffer(2)]],
                    device const uint *bins [[buffer(3)]],
                    device float2 *output [[buffer(4)]],
                    constant uint4 &tile [[buffer(5)]],
                    uint2 local [[thread_position_in_grid]]) {
    uint2 address = local + tile.xy;
    uint cell = address.x / 16 + (address.y / 16) * tile.w;
    float2 pixel = float2(address) + 0.5;
    float2 winner = 0;
    // Lists retain the ascending GLB face order. Equal depths keep the first.
    for (uint j = bins[cell]; j < bins[cell + 1]; j++) {
        uint face = bins[j];
        uint a = indices[3*face], b = indices[3*face+1], c = indices[3*face+2];
        float2 u = (film[a].xy - pixel) + low[a];
        float2 v = (film[b].xy - pixel) + low[b];
        float2 w = (film[c].xy - pixel) + low[c];
        float x = edge(v,w), y = edge(w,u), z = edge(u,v);
        if (min(x,min(y,z)) < 0 && max(x,max(y,z)) > 0) continue;
        float sum = x + y + z;
        if (sum == 0) continue;
        float d = film[a].z + ((film[b].z - film[a].z)*y + (film[c].z - film[a].z)*z) / sum;
        if (winner.x == 0 || d < winner.y) winner = float2(float(face+1), d);
    }
    output[local.y * tile.z + local.x] = winner;
}
"""

struct Visibility {
    let pipeline: MTLComputePipelineState
    let bins, output: MTLBuffer
    let width, columns: Int
    var bytes: Int { bins.allocatedSize + output.allocatedSize }

    init(device: MTLDevice, library: MTLLibrary, projected: [SIMD3<Float>],
         scene: Scene, width: Int, height: Int,
         cached: (pipeline: MTLComputePipelineState, output: MTLBuffer)? = nil) throws {
        self.width = width
        let columns = (scene.width + 15) / 16
        self.columns = columns
        var buckets = [[UInt32]](repeating: [], count: columns * ((scene.height + 15) / 16))
        var references = 0
        for i in stride(from: 0, to: scene.indices.count, by: 3) {
            let a = projected[Int(scene.indices[i])]
            let b = projected[Int(scene.indices[i + 1])]
            let c = projected[Int(scene.indices[i + 2])]
            // A one-pixel guard prevents binning from deciding any edge case.
            let lo = simd_max(SIMD3<Float>.zero, simd_min(a, simd_min(b, c)) - 1)
            let hi = simd_min(SIMD3(Float(scene.width - 1), Float(scene.height - 1), 0),
                              simd_max(a, simd_max(b, c)) + 1)
            guard hi.x >= lo.x && hi.y >= lo.y else { continue }
            for row in Int(lo.y)/16...Int(hi.y)/16 {
                for col in Int(lo.x)/16...Int(hi.x)/16 {
                    let cell = row * columns + col
                    references += 1
                    try check(references <= 2_000_000 && buckets[cell].count < 1024,
                              "Projected overlap exceeds the bounded compute trial.")
                    buckets[cell].append(UInt32(i / 3))
                }
            }
        }
        var packed = [UInt32](repeating: 0, count: buckets.count + 1)
        packed.reserveCapacity(packed.count + references)
        for (i, bucket) in buckets.enumerated() {
            packed[i] = UInt32(packed.count)
            packed.append(contentsOf: bucket)
        }
        packed[buckets.count] = UInt32(packed.count)
        guard let bins = device.makeBuffer(bytes: packed, length: packed.count * 4)
        else { throw Failure("Metal visibility bins unavailable.") }
        self.bins = bins
        if let cached {
            try check(cached.output.length >= width * height * 8, "Visibility buffer too small.")
            pipeline = cached.pipeline
            output = cached.output
        } else {
            guard let kernel = library.makeFunction(name: "visible"),
                  let buffer = device.makeBuffer(length: width * height * 8, options: .storageModeShared)
            else { throw Failure("Metal visibility buffers unavailable.") }
            pipeline = try device.makeComputePipelineState(function: kernel)
            output = buffer
        }
    }

    func encode(_ cmd: MTLCommandBuffer, _ x: Int, _ y: Int, _ w: Int, _ h: Int,
                _ film: MTLBuffer, _ low: MTLBuffer, _ index: MTLBuffer) throws {
        guard let encoder = cmd.makeComputeCommandEncoder() else { throw Failure("Metal compute unavailable.") }
        var tile = SIMD4<UInt32>(UInt32(x), UInt32(y), UInt32(width), UInt32(columns))
        encoder.setComputePipelineState(pipeline)
        for (i, buffer) in [film, low, index, bins, output].enumerated() {
            encoder.setBuffer(buffer, offset: 0, index: i)
        }
        encoder.setBytes(&tile, length: 16, index: 5)
        encoder.dispatchThreads(MTLSize(width: w, height: h, depth: 1),
                                threadsPerThreadgroup: MTLSize(width: 16, height: 8, depth: 1))
        encoder.endEncoding()
    }
}
