// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Owned by one scene selection in one window. An offscreen reader never
/// replaces another document's grid, even for a fork with the same scene ID.
@MainActor @Observable
final class SceneSurfaceModel {
    private(set) var result: SceneSurfaceRead?
    private(set) var control: TerrainOperationControl?
    private(set) var error: String?
    private var attempt = UUID()

    func clear() {
        attempt = UUID()
        control?.cancel()
        control = nil
        result = nil
        error = nil
    }

    @discardableResult
    func inspect(_ engine: Engine, sceneID: String, revision: UInt64,
                 window: SceneReadWindow? = nil) -> Task<Void, Never>? {
        clear()
        let token = attempt
        let owner = engine.documentLifecycleControl()
        do {
            let stop = try TerrainOperationControl()
            control = stop
            return Task { [weak self] in
                do {
                    let value = try await Task.detached(priority: .userInitiated) {
                        try engine.readSceneSurface(sceneId: sceneID, window: window,
                                                    expectedRevision: revision, control: stop)
                    }.value
                    guard let self, token == self.attempt else { return }
                    self.control = nil
                    guard !owner.isClosed(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId(),
                          engine.revision() == revision, !stop.isCancelled() else {
                        self.error = "The scene changed. Inspect coverage again."
                        return
                    }
                    self.result = value
                } catch {
                    guard let self, token == self.attempt else { return }
                    self.control = nil
                    self.error = tableErrorMessage(error)
                }
            }
        } catch {
            self.error = tableErrorMessage(error)
            return nil
        }
    }
}

func sceneImage(_ rgba: Data, width: UInt32, height: UInt32) -> CGImage? {
    guard width > 0, height > 0, width <= 4096, height <= 4096,
          rgba.count == 4 * Int(width) * Int(height),
          let space = CGColorSpace(name: CGColorSpace.sRGB),
          let provider = CGDataProvider(data: rgba as CFData) else { return nil }
    return CGImage(width: Int(width), height: Int(height), bitsPerComponent: 8, bitsPerPixel: 32,
                   bytesPerRow: Int(width) * 4, space: space,
                   bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                   provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
}

@MainActor
struct StudioSceneSurface: View {
    let document: MapDocument
    let sceneID: String
    let revision: UInt64
    @State private var model = SceneSurfaceModel()
    @State private var tint = true
    @State private var column = 0
    @State private var row = 0
    @State private var coverage: SceneCoverage?
    @State private var image: CGImage?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Surface").font(.headline)
                Spacer()
                if model.control != nil {
                    ProgressView().controlSize(.small)
                    Button("Stop") { model.clear() }
                } else {
                    Button("Inspect coverage") { inspect() }
                }
            }
            if let error = model.error {
                TerrainDiagnosticsView(messages: [error], maximumHeight: 80)
            } else if let result = model.result, let info = coverage, let image {
                Toggle("Elevation tint", isOn: $tint)
                HStack(alignment: .top, spacing: 14) {
                    grid(info, image)
                    VStack(alignment: .leading, spacing: 8) {
                        Text(info.gridCrs).textSelection(.enabled)
                        Text("\(info.resolutionM.formatted()) m grid · every \(info.stride) cells")
                        Text("\(info.validCount) of \(info.width * info.height) samples valid")
                        Text(info.datum ?? "Vertical datum unknown. Keep this surface separate.")
                        if let sample = result.sample(x: UInt32(column), y: UInt32(row)) {
                            Divider()
                            Text("Cell \(sample.column), \(sample.row)").font(.headline)
                            Text("E \(sample.eastingM.formatted()) m\nN \(sample.northingM.formatted()) m")
                            Text(sample.elevationM.map { "\($0.formatted()) m elevation" } ?? "Gap · no elevation")
                                .font(.headline)
                        }
                    }.monospacedDigit().frame(maxWidth: .infinity, alignment: .leading)
                }
                HStack {
                    Stepper("Column \(column)", value: $column, in: 0...(Int(info.width) - 1))
                    Stepper("Row \(row)", value: $row, in: 0...(Int(info.height) - 1))
                }.help("Move among the sampled cells. Coordinates above refer to the original terrain grid.")
                DisclosureGroup("Surface version") {
                    Text(info.generation).textSelection(.enabled).font(.caption.monospaced())
                }
            } else if model.control == nil {
                Text("Read local physical elevations. Gaps remain unfilled.").foregroundStyle(.secondary)
            }
        }
        .onChange(of: model.result.map { ObjectIdentifier($0) }) { refreshImage() }
        .onChange(of: tint) { refreshImage() }
        .onDisappear { model.clear() }
    }

    private func inspect() {
        coverage = nil
        image = nil
        row = 0
        column = 0
        model.inspect(document.engine, sceneID: sceneID, revision: revision)
    }

    private func refreshImage() {
        coverage = model.result?.coverage(tint: tint)
        image = coverage.flatMap { sceneImage($0.rgba, width: $0.width, height: $0.height) }
    }

    private func grid(_ info: SceneCoverage, _ image: CGImage) -> some View {
        Image(decorative: image, scale: 1)
            .resizable().interpolation(.none)
            .aspectRatio(contentMode: .fit)
            .background(.quaternary)
            .overlay {
                GeometryReader { box in
                    let dx = box.size.width / CGFloat(info.width)
                    let dy = box.size.height / CGFloat(info.height)
                    ZStack(alignment: .topLeading) {
                        Color.clear.contentShape(Rectangle()).onTapGesture { point in
                            column = max(0, min(Int(info.width) - 1, Int(point.x / dx)))
                            row = max(0, min(Int(info.height) - 1, Int(point.y / dy)))
                        }
                        Circle().stroke(.white, lineWidth: 2).shadow(radius: 1)
                            .frame(width: 10, height: 10)
                            .position(x: (CGFloat(column) + 0.5) * dx, y: (CGFloat(row) + 0.5) * dy)
                            .allowsHitTesting(false)
                    }
                }
            }
            .frame(maxWidth: 320, maxHeight: 290)
            .accessibilityLabel("Sampled elevation coverage. Use the column and row controls to inspect cells.")
    }
}
