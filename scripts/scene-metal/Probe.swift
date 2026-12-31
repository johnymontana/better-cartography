// Independent reader for the bounded development probe in ADR 0018.
// Deliberately supports only the single interleaved terrain primitive.
import CoreGraphics
import CryptoKit
import Foundation
import ImageIO

struct Failure: Error, CustomStringConvertible {
    let description: String
    init(_ message: String) { description = message }
}

func check(_ ok: Bool, _ message: String) throws {
    if !ok { throw Failure(message) }
}

struct Camera: Decodable {
    let target_e_m, target_n_m, target_h_m, heading_deg, depression_deg, width_m, pivot_m, exaggeration: Double
}

struct Control: Decodable {
    let x, y: Int
    let depth_m, east_m, north_m, height_m: Double
}

private struct Measurement: Decodable {
    let probe_version, model_height_factor, model_vertices, triangles, ppi: Int
    let profile_fingerprint: String
    let plate_px: [Int]
    let model_local_origin_east_north_height_m: [Double]
    let camera: Camera
    let depth_controls: [Control]
}

private struct Receipt: Decodable {
    struct Entry: Decodable {
        let name, sha256: String
        let bytes: Int
    }
    struct Grid: Decodable {
        let origin_center_m: [Double]
        let spacing_m: Double
        let samples: [Int]
    }
    let writer, fingerprint: String
    let artifacts: [Entry]
    let registration: Grid
}

struct Scene {
    let width, height: Int
    let camera: Camera
    let origin: SIMD3<Double> // easting, northing, elevation
    let vertices: [SIMD3<Float>] // local GLB x, y, z = east, up, south
    let indices: [UInt32]
    let controls: [Control]
    let proofAlpha: [UInt8]
    let gridError: Double
    let modelHash: String
}

private func alpha(_ data: Data) throws -> [UInt8] {
    guard let source = CGImageSourceCreateWithData(data as CFData, nil),
          let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
          props[kCGImagePropertyPixelWidth] as? Int == 3600, props[kCGImagePropertyPixelHeight] as? Int == 2400,
          let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
    else { throw Failure("Expected a 3600 × 2400 proof.") }
    var bytes = [UInt8](repeating: 0, count: 3600 * 2400 * 2)
    try bytes.withUnsafeMutableBytes { buffer in
        guard let context = CGContext(data: buffer.baseAddress, width: 3600, height: 2400, bitsPerComponent: 8,
                                      bytesPerRow: 7200, space: CGColorSpaceCreateDeviceGray(),
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { throw Failure("Cannot decode proof alpha.") }
        context.draw(image, in: CGRect(x: 0, y: 0, width: 3600, height: 2400))
    }
    return stride(from: 1, to: bytes.count, by: 2).map { bytes[$0] }
}

func readProbe(_ folder: URL) throws -> Scene {
    func read(_ name: String, limit: Int) throws -> Data {
        let url = folder.appendingPathComponent(name)
        let info = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey, .isSymbolicLinkKey])
        try check(info.isRegularFile == true && info.isSymbolicLink == false && (info.fileSize ?? Int.max) <= limit,
                  "Invalid probe file \(name).")
        return try Data(contentsOf: url)
    }
    let decoder = JSONDecoder()
    let receipt = try decoder.decode(Receipt.self, from: read("receipt.json", limit: 1 << 20))
    try check(receipt.writer == "scene-development-probe/1" && receipt.artifacts.count == 3, "Expected a paired receipt.")
    func verified(_ name: String, limit: Int) throws -> Data {
        let data = try read(name, limit: limit)
        let hash = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        try check(receipt.artifacts.contains { $0.name == name && $0.bytes == data.count && $0.sha256 == hash },
                  "Receipt mismatch for \(name).")
        return data
    }
    let m = try decoder.decode(Measurement.self, from: verified("measurement.json", limit: 8 << 20))
    let g = receipt.registration
    let c = m.camera
    let xyz = m.model_local_origin_east_north_height_m
    try check(m.probe_version == 1 && m.profile_fingerprint == receipt.fingerprint && m.model_height_factor == 1
              && m.plate_px == [3600, 2400] && m.ppi == 300 && xyz.count == 3 && xyz[2] == 0
              && g.samples.count == 2 && g.samples.allSatisfy { (2...257).contains($0) }
              && g.origin_center_m.count == 2 && g.spacing_m > 0 && c.width_m > 0
              && (0..<360).contains(c.heading_deg) && (10...90).contains(c.depression_deg)
              && (0.5...4).contains(c.exaggeration) && (3...66049).contains(m.model_vertices)
              && (1...131072).contains(m.triangles) && (1...560).contains(m.depth_controls.count)
              && m.depth_controls.allSatisfy { (0..<3600).contains($0.x) && (0..<2400).contains($0.y) },
              "Expected a bounded paired probe with real CPU depth controls.")
    let glb = try verified("probe.glb", limit: 8 << 20)
    func word(_ i: Int) -> Int {
        glb.withUnsafeBytes { Int($0.loadUnaligned(fromByteOffset: i, as: UInt32.self).littleEndian) }
    }
    try check(glb.count >= 28 && word(0) == 0x46546c67 && word(4) == 2 && word(8) == glb.count
              && word(16) == 0x4e4f534a && word(12) <= glb.count - 28, "Malformed GLB header.")
    let bin = 28 + word(12)
    let bytes = 20 * m.model_vertices
    guard word(bin - 4) == 0x004e4942, word(bin - 8) == glb.count - bin, bytes + 12 * m.triangles <= glb.count - bin,
          let doc = try JSONSerialization.jsonObject(with: glb[20..<(bin - 8)]) as? [String: Any],
          let asset = doc["asset"] as? [String: Any], asset["generator"] as? String == "Better Cartography development probe",
          let meshes = doc["meshes"] as? [[String: Any]], meshes.count == 1,
          let primitives = meshes[0]["primitives"] as? [[String: Any]], primitives.count == 1,
          primitives[0]["attributes"] as? [String: Int] == ["POSITION": 0, "TEXCOORD_0": 1],
          primitives[0]["indices"] as? Int == 2,
          let access = doc["accessors"] as? [[String: Any]], access.count == 3,
          let views = doc["bufferViews"] as? [[String: Any]], views.count == 3,
          (views[0]["byteOffset"] as? Int ?? 0) == 0,
          views[0]["byteStride"] as? Int == 20, views[0]["byteLength"] as? Int == bytes,
          views[1]["byteOffset"] as? Int == bytes, views[1]["byteLength"] as? Int == 12 * m.triangles,
          access.compactMap({ $0["componentType"] as? Int }) == [5126, 5126, 5125],
          access.compactMap({ $0["bufferView"] as? Int }) == [0, 0, 1],
          access.compactMap({ $0["type"] as? String }) == ["VEC3", "VEC2", "SCALAR"],
          access.map({ $0["byteOffset"] as? Int ?? 0 }) == [0, 12, 0],
          access.compactMap({ $0["count"] as? Int }) == [m.model_vertices, m.model_vertices, m.triangles * 3]
    else { throw Failure("Unrecognized GLB layout.") }
    var vertices = [SIMD3<Float>]()
    var error = 0.0
    for i in 0..<m.model_vertices {
        func f(_ j: Int) -> Float { Float(bitPattern: UInt32(word(bin + i * 20 + j * 4))) }
        let v = SIMD3(f(0), f(1), f(2))
        let col = Double(f(3)) * Double(g.samples[0]) - 0.5
        let row = Double(f(4)) * Double(g.samples[1]) - 0.5
        try check(v.y.isFinite && abs(col - col.rounded()) < 0.0001 && abs(row - row.rounded()) < 0.0001
                  && col.rounded() >= 0 && col.rounded() < Double(g.samples[0])
                  && row.rounded() >= 0 && row.rounded() < Double(g.samples[1]), "Invalid coordinate or UV.")
        let dx = xyz[0] + Double(v.x) - (g.origin_center_m[0] + col.rounded() * g.spacing_m)
        let dy = xyz[1] - Double(v.z) - (g.origin_center_m[1] - row.rounded() * g.spacing_m)
        try check(hypot(dx, dy) <= 0.01, "Grid registration exceeds 1 cm.")
        error = max(error, hypot(dx, dy))
        vertices.append(v)
    }
    let indices = (0..<(3 * m.triangles)).map { UInt32(word(bin + bytes + $0 * 4)) }
    try check(indices.allSatisfy { $0 < m.model_vertices }, "Invalid vertex index.")
    return try Scene(width: 3600, height: 2400, camera: c, origin: SIMD3(xyz), vertices: vertices,
                     indices: indices, controls: m.depth_controls, proofAlpha: alpha(verified("proof.png", limit: 40 << 20)),
                     gridError: error, modelHash: receipt.artifacts.first { $0.name == "probe.glb" }?.sha256 ?? "")
}
