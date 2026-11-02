// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Retained by the document's workspace while the user inspects the canvas.
@MainActor @Observable
final class TerrainSurfaceRecipeModel {
    let document: MapDocument
    let stage = TerrainVectorRecipeRun()
    var sourceID = ""
    var azimuth = "315"
    var altitude = "45"
    var zFactor = "1"
    var fillSmallVoids = false
    var contourInterval = "100"
    var name = "Terrain surface"
    var notice: String?
    private(set) var stoppingID: String?

    init(document: MapDocument) { self.document = document }

    var sources: [LayerSummary] { document.state.layers.filter { $0.kind == "terrain" } }
    var options: TerrainSurfaceOptions? {
        guard sources.contains(where: { $0.id == sourceID }),
              let a = Double(azimuth), a.isFinite, (0...360).contains(a),
              let h = Double(altitude), h.isFinite, h > 0, h <= 90,
              let z = Double(zFactor), z.isFinite, z > 0,
              let interval = Double(contourInterval), interval.isFinite, interval > 0 else { return nil }
        return TerrainSurfaceOptions(sourceLayerId: sourceID, azimuthDeg: a, altitudeDeg: h,
                                    zFactor: z, fillSmallVoids: fillSmallVoids, contourIntervalM: interval)
    }

    func selectInitialSource() {
        guard sourceID.isEmpty else { return }
        sourceID = sources.first(where: { $0.id == document.state.selectedLayerID })?.id ?? sources.first?.id ?? ""
    }

    func reopen(layerID: String) {
        stage.discard()
        notice = nil
        do {
            guard let saved = try document.engine.terrainSurfaceRecipe(layerId: layerID) else {
                notice = "This layer has no saved terrain surface recipe."
                return
            }
            sourceID = saved.sourceLayerId
            azimuth = String(saved.azimuthDeg)
            altitude = String(saved.altitudeDeg)
            zFactor = String(saved.zFactor)
            fillSmallVoids = saved.fillSmallVoids
            contourInterval = String(saved.contourIntervalM)
            name = (document.state.layers.first { $0.id == layerID }?.name ?? "Terrain surface") + " copy"
            notice = "Saved parameters loaded. Run to prepare a new result."
        } catch { notice = tableErrorMessage(error) }
    }

    @discardableResult func run() -> Task<Void, Never>? {
        guard stoppingID == nil, let options else { return nil }
        notice = nil
        return stage.run(.surface(options), in: document)
    }
    func stop() {
        guard let id = stage.jobID else { return }
        stage.discard()
        stoppingID = id
        notice = "Stop requested. Waiting for terrain processing to finish."
        Task { [weak self, engine = document.engine] in
            while let record = engine.jobRecord(jobId: id),
                  [.queued, .running, .cancelling].contains(record.state) {
                guard self?.stoppingID == id else { return }
                try? await Task.sleep(for: .milliseconds(150))
            }
            guard let self, self.stoppingID == id else { return }
            self.stoppingID = nil
            if let record = engine.jobRecord(jobId: id), record.state == .failed {
                self.notice = record.diagnostic ?? "Terrain processing failed."
            } else {
                self.notice = "Run discarded. No layers were added."
            }
        }
    }
    func add() {
        if stage.add(to: document, name: name, action: "Build Terrain Surface") {
            notice = "Added “\(name)” with shaded relief and contours."
        }
    }
}

struct TerrainSurfaceRecipeForm: View {
    @Bindable var model: TerrainSurfaceRecipeModel
    @State private var locked = false

    private func parameter(_ label: String, text: Binding<String>) -> some View {
        LabeledContent(label) {
            TextField(label, text: text)
                .frame(width: 100)
                .multilineTextAlignment(.trailing)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Picker("Elevation input", selection: model.stage.input($model.sourceID)) {
                if model.sourceID.isEmpty { Text("Choose a DEM").tag("") }
                if !model.sourceID.isEmpty && !model.sources.contains(where: { $0.id == model.sourceID }) {
                    Text("Missing source DEM").tag(model.sourceID)
                }
                ForEach(model.sources, id: \.id) { source in Text(source.name).tag(source.id) }
            }
            if model.sources.isEmpty { Text("Import a local elevation dataset to use this recipe.").font(.callout) }
            GroupBox("Shaded relief") {
                VStack(alignment: .leading, spacing: 8) {
                    parameter("Light azimuth (°)", text: model.stage.input($model.azimuth))
                    parameter("Light altitude (°)", text: model.stage.input($model.altitude))
                    parameter("Vertical exaggeration", text: model.stage.input($model.zFactor))
                    Toggle("Fill small interior voids for relief", isOn: model.stage.input($model.fillSmallVoids))
                    if model.fillSmallVoids {
                        Text("Uses inverse-distance weighting for interior holes up to four grid cells in area.")
                            .font(.caption)
                    }
                }.padding(4)
            }
            GroupBox("Contours") {
                VStack(alignment: .leading, spacing: 8) {
                    parameter("Contour interval (metres)", text: model.stage.input($model.contourInterval))
                    Text("Every fifth level is an index contour. Lines follow the original elevation samples and preserve gaps.")
                        .font(.caption).foregroundStyle(.secondary)
                }.padding(4)
            }
            LabeledContent("Result group name") {
                TextField("Result group name", text: $model.name)
            }
            if model.sources.contains(where: { $0.id == model.sourceID }), model.options == nil {
                Text("Enter an azimuth from 0 to 360°, an altitude above 0 and up to 90°, and positive values for exaggeration and contour interval.")
                    .font(.caption)
            }
            if !model.stage.request.isLoading {
                Button("Run") { model.run() }.disabled(model.options == nil || locked || model.stoppingID != nil)
            }
        }
        .disabled(model.stage.request.isLoading || locked)
        .frame(maxWidth: 520, alignment: .leading)
        .onAppear { model.selectInitialSource() }
        .onChange(of: model.document.state.refreshGeneration) {
            model.stage.documentChanged(model.document)
            model.selectInitialSource()
        }
        .onReceive(model.document.publisher(for: \.isLocked, options: [.initial, .new])) {
            locked = $0
            model.stage.documentChanged(model.document)
        }
    }
}

struct TerrainSurfaceRecipeResults: View {
    let model: TerrainSurfaceRecipeModel
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let message = model.stage.message { Text(message).textSelection(.enabled) }
            if let notice = model.notice { Text(notice).textSelection(.enabled) }
            if model.stage.request.isLoading {
                TimelineView(.periodic(from: .now, by: 0.25)) { _ in
                    let progress = model.stage.jobID.flatMap { model.document.engine.jobRecord(jobId: $0)?.progress }
                    if let p = progress, let total = p.total, total > 0 {
                        ProgressView(p.stage, value: Double(p.done), total: Double(total))
                        Text("\(p.done.formatted()) of \(total.formatted()) tiles").font(.caption)
                    } else {
                        ProgressView(progress?.stage ?? "Starting terrain recipe…").controlSize(.small)
                    }
                }
                Button("Stop") { model.stop() }
            } else if let preview = model.stage.surfacePreview {
                if let image = preview.image {
                    Image(decorative: image, scale: 1).resizable().interpolation(.none)
                        .aspectRatio(contentMode: .fit).frame(maxWidth: 240, maxHeight: 240)
                        .accessibilityLabel("Computed shaded relief thumbnail")
                }
                Text("Computed relief · \(preview.width) × \(preview.height) preview")
                Text("\(preview.contourCount.formatted()) contour features")
                Text("Add both layers as one group.").font(.caption)
                HStack {
                    Button("Discard") { model.stage.discard() }
                    Button("Add to Map") { model.add() }
                        .disabled(model.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || model.document.isLocked)
                }
            } else if model.stage.message == nil && model.notice == nil {
                Text("Run to preview the shaded relief and contour feature count.")
                    .foregroundStyle(.secondary)
            }
        }
    }
}

private extension TerrainSurfacePreview {
    var image: CGImage? {
        guard width > 0, height > 0, let colorSpace = CGColorSpace(name: CGColorSpace.linearSRGB),
              let provider = CGDataProvider(data: rgba as CFData) else { return nil }
        return CGImage(width: Int(width), height: Int(height), bitsPerComponent: 8, bitsPerPixel: 32,
                       bytesPerRow: 4 * Int(width), space: colorSpace,
                       bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
                       provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }
}
