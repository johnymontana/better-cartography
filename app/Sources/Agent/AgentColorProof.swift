// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreImage
import ImageIO
import SwiftUI

/// A local view of the composited, opaque map. The engine has already drawn
/// the text, halos, imagery, terrain and antialiasing. Nothing goes to a model.
struct AgentColorProof: Sendable {
    enum Mode: String, CaseIterable, Sendable {
        case original = "Original", gray = "Grayscale", protan = "Protan", deutan = "Deutan", tritan = "Tritan"

        /// Linear RGB, rows in output channel order. Machado, Oliveira &
        /// Fernandes (2009), severity 1.0. See docs/color-accessibility.md.
        var rows: [[CGFloat]] {
            switch self {
            case .original: []
            case .gray: Array(repeating: [0.2126, 0.7152, 0.0722], count: 3)
            case .protan: [
                [0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]
            ]
            case .deutan: [
                [0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]
            ]
            case .tritan: [
                [1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602], [0.004733, 0.691367, 0.303900]
            ]
            }
        }
    }

    let revision: UInt64
    let images: [Mode: CGImage]

    /// The same local-only, bounded 72 dpi preview used by the catalog. A
    /// missing transform remains absent, never replaced with the original.
    static func render(engine: Engine, width: Int, height: Int) async throws -> Self {
        guard (64...1024).contains(width), (64...1024).contains(height) else { throw CocoaError(.validationNumberTooLarge) }
        let revision = engine.revision()
        let result = try await Task.detached(priority: .userInitiated) {
            let data = try engine.renderMapPng(width: UInt32(width), height: UInt32(height), extent: nil)
            guard let source = CGImageSourceCreateWithData(data as CFData, nil),
                  let image = CGImageSourceCreateImageAtIndex(source, 0, nil),
                  image.width == width, image.height == height else { throw CocoaError(.fileReadCorruptFile) }
            return Self(revision: revision, images: simulate(image))
        }.value
        try Task.checkCancellation()
        guard revision == engine.revision() else { throw CocoaError(.userCancelled) }
        return result
    }

    static func simulate(_ image: CGImage) -> [Mode: CGImage] {
        var output: [Mode: CGImage] = [.original: image]
        guard let linear = CGColorSpace(name: CGColorSpace.linearSRGB),
              let srgb = CGColorSpace(name: CGColorSpace.sRGB) else { return output }
        let context = CIContext(options: [.workingColorSpace: linear, .cacheIntermediates: false])
        let input = CIImage(cgImage: image, options: [.colorSpace: srgb])
        for mode in Mode.allCases where mode != .original {
            let vectors = mode.rows.map { CIVector(x: $0[0], y: $0[1], z: $0[2], w: 0) }
            guard let filter = CIFilter(name: "CIColorMatrix", parameters: [
                kCIInputImageKey: input, "inputRVector": vectors[0], "inputGVector": vectors[1], "inputBVector": vectors[2]
            ]), let value = filter.outputImage else { continue }
            output[mode] = context.createCGImage(value, from: input.extent, format: .RGBA8, colorSpace: srgb)
        }
        return output
    }
}

struct AgentColorProofButton: View {
    let document: MapDocument
    @State private var open = false

    var body: some View {
        Button("Review current map…") { open = true }
            .sheet(isPresented: $open) { AgentColorProofSheet(document: document) }
    }
}

private struct AgentColorProofSheet: View {
    let document: MapDocument
    @Environment(\.dismiss) private var dismiss
    @State private var width = 640
    @State private var height = 400
    @State private var target = [640, 400]
    @State private var mode = AgentColorProof.Mode.gray
    @State private var result: AgentColorProof?
    @State private var unavailable = false
    @State private var requestID = UUID()

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Screen proof").font(.title2.bold())
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            HStack {
                Text("Target pixels")
                TextField("Width", value: $width, format: .number).frame(width: 70)
                Text("×")
                TextField("Height", value: $height, format: .number).frame(width: 70)
                Button("Render current view") {
                    target = [width, height]
                    requestID = UUID()
                }.disabled(!(64...1024).contains(width) || !(64...1024).contains(height))
                Text("64–1024 per side").foregroundStyle(.secondary)
            }
            Picker("Simulation", selection: $mode) {
                ForEach(AgentColorProof.Mode.allCases, id: \.self) { Text($0.rawValue).tag($0) }
            }.pickerStyle(.segmented).labelsHidden()
            Group {
                if let proof = result, let image = proof.images[mode] {
                    ScrollView([.horizontal, .vertical]) {
                        Image(decorative: image, scale: 1).interpolation(.none)
                            .accessibilityLabel("\(mode.rawValue) map")
                    }
                } else if unavailable || result != nil {
                    Text("Unverified. The render or simulation is unavailable. Check the map and try again.")
                } else {
                    ProgressView("Rendering current view…")
                }
            }.frame(width: 660, height: 410)
            if let result {
                Text("Snapshot · revision \(result.revision) · \(target[0]) × \(target[1]) px · 72 dpi")
                if document.state.revision != result.revision {
                    Text("The map has changed. Render the current view again.").foregroundStyle(.orange)
                }
            }
            Text("Review adjacent classes, thin lines and labels on bright and dark backgrounds. Compare the linked key separately in Layout.")
            Text("Local screen estimate · linear sRGB luminance or Machado et al. (2009), severity 1.0. Print and individual vision remain unverified.")
                .font(.caption).foregroundStyle(.secondary)
        }
        .frame(width: 660).padding(20)
        .task(id: requestID) {
            result = nil
            unavailable = false
            do {
                result = try await AgentColorProof.render(engine: document.engine, width: target[0], height: target[1])
            } catch {
                if !Task.isCancelled { unavailable = true }
            }
        }
    }
}
