// Branch-only S10 comparison. Compare channel bytes after decoding the same
// opaque baseline JPEG. This isolates decoder error from encoder loss (S1).
import Compression
import CoreGraphics
import Foundation
import ImageIO
import Metal

enum Failure: Error { case invalid(String) }

struct Stats {
    var bins = Array(repeating: 0, count: 256)
    var tiles = 0

    mutating func add(_ reference: [UInt8], _ actual: [UInt8]) {
        precondition(reference.count == actual.count)
        tiles += 1
        for i in reference.indices {
            bins[abs(Int(reference[i]) - Int(actual[i]))] += 1
        }
    }

    func report(_ label: String) {
        let n = bins.reduce(0, +)
        guard n > 0 else { return }
        func percentile(_ p: Double) -> Int {
            var total = 0
            for (i, count) in bins.enumerated() {
                total += count
                if Double(total) >= ceil(p * Double(n)) { return i }
            }
            return 255
        }
        let squared = bins.enumerated().reduce(0) { $0 + $1.element * $1.offset * $1.offset }
        let rms = sqrt(Double(squared) / Double(n))
        print(label, tiles, n, n - bins[0], percentile(0.95), percentile(0.99),
              percentile(0.999), percentile(0.9999), percentile(1),
              String(format: "%.6f", rms), bins.dropFirst(3).reduce(0, +))
    }
}

func inflate(_ url: URL, size: Int) throws -> [UInt8] {
    let input = try Data(contentsOf: url)
    // The spare byte distinguishes an exact fit from truncation at the limit.
    var bytes = [UInt8](repeating: 0, count: size + 1)
    let decoded = try input.withUnsafeBytes { raw throws -> Int in
        guard let p = raw.bindMemory(to: UInt8.self).baseAddress else {
            throw Failure.invalid("empty stream")
        }
        return compression_decode_buffer(&bytes, size + 1, p, raw.count, nil, COMPRESSION_ZLIB)
    }
    guard decoded == size else { throw Failure.invalid("inflated length: \(url.lastPathComponent)") }
    bytes.removeLast()
    return bytes
}

func jpeg(_ url: URL) throws -> [UInt8] {
    guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
          let image = CGImageSourceCreateImageAtIndex(source, 0, nil),
          let space = CGColorSpace(name: CGColorSpace.sRGB) else {
        throw Failure.invalid("JPEG decode")
    }
    let w = image.width, h = image.height
    let layout = CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.noneSkipLast.rawValue
    var rgba = [UInt8](repeating: 0, count: w * h * 4)
    try rgba.withUnsafeMutableBytes { bytes in
        guard let context = CGContext(data: bytes.baseAddress, width: w, height: h,
            bitsPerComponent: 8, bytesPerRow: w * 4, space: space, bitmapInfo: layout)
        else { throw Failure.invalid("bitmap layout") }
        context.interpolationQuality = .none
        context.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
    }
    var rgb = [UInt8]()
    rgb.reserveCapacity(w*h*3)
    for i in stride(from: 0, to: rgba.count, by: 4) {
        rgb.append(rgba[i])
        rgb.append(rgba[i+1])
        rgb.append(rgba[i+2])
    }
    return rgb
}

// A masked frame containing two source-over bands, over an opaque base.
// The CPU rounds each step in premultiplied bytes. Metal rounds on final store.
func reference(_ base: [UInt8], _ rgba: [UInt8], _ mask: [UInt8]) -> [UInt8] {
    func mul(_ a: Int, _ b: Int) -> Int { (a * b + 127) / 255 }
    var bytes = base
    for i in mask.indices {
        let x = 4*i, y = 4*(mask.count - i - 1), m = Int(mask[i])
        let inv = 255 - Int(rgba[x+3])
        let alpha = mul(m, Int(rgba[x+3]) + mul(Int(rgba[y+3]), inv))
        for c in 0..<4 {
            let band = Int(rgba[x+c]) + mul(Int(rgba[y+c]), inv)
            bytes[x+c] = UInt8(clamping: mul(m, band) + mul(Int(base[x+c]), 255-alpha))
        }
    }
    return bytes
}

struct Composite {
    let device: MTLDevice
    let queue: MTLCommandQueue
    let pipeline: MTLComputePipelineState

    init?() throws {
        guard let gpu = MTLCreateSystemDefaultDevice() else { return nil }
        let code = """
        #include <metal_stdlib>
        using namespace metal;
        kernel void compose(device uchar4 *base [[buffer(0)]], device uchar4 *rgba [[buffer(1)]],
            device uchar *mask [[buffer(2)]], device uchar4 *out [[buffer(3)]],
            constant uint &count [[buffer(4)]], uint i [[thread_position_in_grid]]) {
            float4 src = float4(rgba[i]) / 255.0f;
            float4 dst = float4(rgba[count - 1 - i]) / 255.0f;
            float4 frame = (src + dst * (1.0f - src.a)) * (float(mask[i]) / 255.0f);
            float4 finalColor = frame * 255.0f + float4(base[i]) * (1.0f - frame.a);
            out[i] = uchar4(rint(clamp(finalColor, 0.0f, 255.0f)));
        }
        """
        let library = try gpu.makeLibrary(source: code, options: nil)
        guard let queue = gpu.makeCommandQueue(), let function = library.makeFunction(name: "compose")
            else { throw Failure.invalid("Metal setup") }
        device = gpu
        self.queue = queue
        pipeline = try gpu.makeComputePipelineState(function: function)
    }

    func run(_ base: [UInt8], _ rgba: [UInt8], _ mask: [UInt8]) throws -> [UInt8] {
        guard let command = queue.makeCommandBuffer(), let pass = command.makeComputeCommandEncoder(),
              let out = device.makeBuffer(length: base.count, options: .storageModeShared)
        else { throw Failure.invalid("Metal buffer") }
        pass.setComputePipelineState(pipeline)
        for (i, input) in [base, rgba, mask].enumerated() {
            guard let buffer = device.makeBuffer(bytes: input, length: input.count, options: .storageModeShared)
            else { throw Failure.invalid("Metal input") }
            pass.setBuffer(buffer, offset: 0, index: i)
        }
        pass.setBuffer(out, offset: 0, index: 3)
        var n = UInt32(mask.count)
        pass.setBytes(&n, length: 4, index: 4)
        pass.dispatchThreads(MTLSize(width: mask.count, height: 1, depth: 1),
            threadsPerThreadgroup: MTLSize(width: pipeline.threadExecutionWidth, height: 1, depth: 1))
        pass.endEncoding()
        command.commit()
        command.waitUntilCompleted()
        guard command.status == .completed else { throw Failure.invalid("Metal dispatch") }
        return Array(UnsafeBufferPointer(start: out.contents().assumingMemoryBound(to: UInt8.self),
                                         count: base.count))
    }
}

let root = URL(fileURLWithPath: CommandLine.arguments[1])
let gpu = try Composite()
print("Metal:", gpu?.device.name ?? "unavailable, shader skipped")
var stats: [String: Stats] = [:]
let dirs = try FileManager.default.contentsOfDirectory(at: root, includingPropertiesForKeys: nil)
guard dirs.count == 9 else { throw Failure.invalid("expected nine tiles") }
for dir in dirs {
    func bytes(_ file: String) throws -> [UInt8] { Array(try Data(contentsOf: dir.appendingPathComponent(file))) }
    let base = try bytes("base")
    let mask = try inflate(dir.appendingPathComponent("a8.deflate"), size: base.count/4)
    let rgba = try inflate(dir.appendingPathComponent("rgba8p.deflate"), size: base.count)
    stats["a8", default: Stats()].add(try bytes("a8"), mask)
    stats["rgba8p", default: Stats()].add(try bytes("rgba8p"), rgba)
    if let gpu {
        stats["Metal", default: Stats()].add(reference(base, rgba, mask), try gpu.run(base, rgba, mask))
    }
    for quality in 80...100 {
        let zune = try bytes("\(quality).rgb")
        let apple = try jpeg(dir.appendingPathComponent("\(quality).jpeg"))
        let sample = dir.lastPathComponent
        let group = ["noise", "odd-edges"].contains(sample) ? sample : "goldens"
        let range = quality >= 90 ? "Q90-100" : "Q80-89"
        for key in ["JPEG", "JPEG-\(quality)", group, range, range+"-"+group, range+"-"+sample+"-tiles"] {
            stats[key, default: Stats()].add(zune, apple)
        }
    }
}
print("codec tiles channels changed p95 p99 p99.9 p99.99 max RMS over2")
for (key, value) in stats.sorted(by: { $0.key < $1.key }) { value.report(key) }
for key in ["a8", "rgba8p", "Metal"] {
    if let value = stats[key], value.bins.dropFirst(key == "Metal" ? 3 : 1).contains(where: { $0 > 0 }) {
        throw Failure.invalid("unexpected error in \(key)")
    }
}
