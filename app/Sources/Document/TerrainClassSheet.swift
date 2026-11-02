// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Combine
import SwiftUI

/// Typed controls for the shared prepared-generation API, using processing cells.
struct TerrainClassSheet: View {
    let document: MapDocument
    let sourceID: String
    let sourceInfo: ClassSourceInfo
    let sourceName: String
    let close: () -> Void
    @State private var name = "Terrain classes"
    @State private var aspect = false
    @State private var boundaries = "0, 5, 15, 30, 45, 90"
    @State private var customArea = false
    @State private var column = "0"
    @State private var row = "0"
    @State private var width = ""
    @State private var height = ""
    @State private var replace = false
    @State private var documentLocked = false
    @State private var run: TerrainVectorRecipeRun

    init(document: MapDocument, sourceID: String, sourceInfo: ClassSourceInfo, sourceName: String,
         request: MetadataRequest, close: @escaping () -> Void) {
        self.document = document
        self.sourceID = sourceID
        self.sourceInfo = sourceInfo
        self.sourceName = sourceName
        self.close = close
        _run = State(initialValue: TerrainVectorRecipeRun(request: request))
    }

    private var options: ClassOptions? {
        let parts = boundaries.split(separator: ",", omittingEmptySubsequences: false)
        let parsed = parts.compactMap { Double($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
        guard !parts.isEmpty, parsed.count == parts.count, parsed.allSatisfy(\.isFinite) else { return nil }
        var aoi: ClassAoi?
        if customArea {
            guard let x = Int64(column), let y = Int64(row), x >= 0, y >= 0,
                  let w = UInt32(width), let h = UInt32(height), w > 0, h > 0 else { return nil }
            aoi = ClassAoi(column: x, row: y, width: w, height: h)
        }
        return ClassOptions(sourceLayerId: sourceID, kind: aspect ? .aspect : .slope,
                            boundariesDeg: parsed, aoi: aoi,
                            replaceLayerId: replace ? sourceID : nil, parentId: nil)
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(sourceInfo.generated ? "Regenerate Class Polygons" : "Generate Class Polygons").font(.headline)
            Text("Source: \(sourceName)").font(.caption).foregroundStyle(.secondary)
            Form {
                if sourceInfo.generated { Toggle("Replace selected layer data", isOn: run.input($replace)) }
                if !replace { TextField("Layer name", text: $name) }
                Picker("Physical measurement", selection: Binding(get: { aspect }, set: { value in
                    run.input($aspect).wrappedValue = value
                    boundaries = value ? "22.5, 67.5, 112.5, 157.5, 202.5, 247.5, 292.5, 337.5" : "0, 5, 15, 30, 45, 90"
                })) {
                    Text("Slope").tag(false)
                    Text("Aspect").tag(true)
                }
                TextField(aspect ? "Range starts (degrees)" : "Range boundaries (degrees)", text: run.input($boundaries))
                Toggle("Use a cell rectangle", isOn: run.input($customArea))
                if customArea {
                    HStack { TextField("Column", text: run.input($column)); TextField("Row", text: run.input($row)) }
                    HStack { TextField("Width", text: run.input($width)); TextField("Height", text: run.input($height)) }
                }
            }.disabled(run.request.isLoading || documentLocked)
            Text(aspect
                 ? "Aspect is downhill, clockwise from grid north. The final range wraps to the first. Flat ground has a separate class."
                 : "Slope ranges must cover 0–90°. Each starts at its lower boundary; only the final range includes its upper boundary.")
                .font(.caption).foregroundStyle(.secondary)
            Text("The processing grid is \(sourceInfo.width) × \(sourceInfo.height) cells. Polygons use physical elevation and exact cell edges; missing neighborhoods remain gaps. Shading exaggeration does not affect classes.")
                .font(.caption).foregroundStyle(.secondary)
            if replace {
                Text("Current styling and the layer name are retained. Changed settings with manual label edits require review before replacement.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            TerrainVectorRecipeActions(run: run, progress: "Reading elevation and joining class boundaries…",
                                       replace: replace, canRun: !documentLocked && options != nil,
                                       canAdd: !documentLocked && (replace || !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty),
                                       start: { if let options { run.run(.classes(options), in: document) } }, add: {
                if run.add(to: document, name: name, action: replace ? "Regenerate Class Polygons" : "Generate Class Polygons") { close() }
            })
        }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
        .onAppear {
            aspect = sourceInfo.kind == .aspect
            boundaries = sourceInfo.boundariesDeg.map { String($0) }.joined(separator: ", ")
            replace = sourceInfo.generated
            if let aoi = sourceInfo.aoi {
                customArea = true; column = String(aoi.column); row = String(aoi.row)
                width = String(aoi.width); height = String(aoi.height)
            } else { width = String(sourceInfo.width); height = String(sourceInfo.height) }
        }
        .onReceive(document.publisher(for: \.isLocked, options: [.initial, .new])) { locked in
            documentLocked = locked
            run.documentChanged(document)
        }
        .onChange(of: document.state.refreshGeneration) { run.documentChanged(document) }
        .onDisappear { run.discard() }
    }
}

extension MapDocument {
    @IBAction func generateTerrainClasses(_ sender: Any?) {
        guard let id = state.selectedLayerID else { return }
        showTerrainClassGeneration(layerID: id)
    }
    func showTerrainClassGeneration(layerID: String) {
        (windowForSheet?.windowController as? MapWindowController)?.showProcessing(.classes, sourceID: layerID)
    }
}
