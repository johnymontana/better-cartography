// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Typed controls over the shared prepare/commit engine API. The rectangle is
/// in processing-grid samples, so changing the canvas never changes the result.
struct ContourSheet: View {
    let document: MapDocument
    let sourceID: String
    let sourceInfo: ContourSourceInfo
    let close: () -> Void
    @State private var name = "Contours"
    @State private var interval = "100"
    @State private var base = "0"
    @State private var feet = false
    @State private var indexEvery = "5"
    @State private var indexOffset = "0"
    @State private var simplify = false
    @State private var tolerance = "1"
    @State private var customArea = false
    @State private var column = "0"
    @State private var row = "0"
    @State private var width = ""
    @State private var height = ""
    @State private var replace = false
    @State private var documentLocked = false
    @State private var run = TerrainVectorRecipeRun()

    private var options: ContourOptions? {
        guard let interval = Double(interval), interval.isFinite, interval > 0,
              let base = Double(base), base.isFinite,
              let frequency = UInt32(indexEvery), frequency > 0,
              let offset = Int64(indexOffset) else { return nil }
        var aoi: ContourAoi?
        if customArea {
            guard let x = Int64(column), let y = Int64(row), x >= 0, y >= 0,
                  let w = UInt32(width), let h = UInt32(height), w >= 2, h >= 2 else { return nil }
            aoi = ContourAoi(column: x, row: y, width: w, height: h)
        }
        var simplification: Double?
        if simplify {
            guard let value = Double(tolerance), value.isFinite, value > 0 else { return nil }
            simplification = value
        }
        return ContourOptions(sourceLayerId: sourceID, interval: interval, base: base,
                              feet: feet, indexEvery: frequency, indexOffset: offset,
                              simplifyToleranceM: simplification, aoi: aoi,
                              replaceLayerId: replace ? sourceID : nil, parentId: nil)
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(sourceInfo.generated ? "Regenerate Contours" : "Generate Contours").font(.headline)
            Form {
                if sourceInfo.generated { Toggle("Replace selected layer data", isOn: run.input($replace)) }
                if !replace { TextField("Layer name", text: $name) }
                Picker("Contour units", selection: run.input($feet)) {
                    Text("Metres").tag(false)
                    Text("International feet").tag(true)
                }
                TextField("Interval", text: run.input($interval))
                TextField("Base elevation", text: run.input($base))
                TextField("Index every N contours", text: run.input($indexEvery))
                TextField("Index level offset", text: run.input($indexOffset))
                Toggle("Simplify lines", isOn: run.input($simplify))
                if simplify { TextField("Tolerance (ground metres)", text: run.input($tolerance)) }
                Toggle("Use a sample rectangle", isOn: run.input($customArea))
                if customArea {
                    HStack { TextField("Column", text: run.input($column)); TextField("Row", text: run.input($row)) }
                    HStack { TextField("Width", text: run.input($width)); TextField("Height", text: run.input($height)) }
                }
            }.disabled(run.request.isLoading || documentLocked)
            Text("The full processing grid is \(sourceInfo.width) × \(sourceInfo.height) samples. Contours use original physical elevation; missing areas remain gaps. Index contours receive a heavier stroke.")
                .font(.caption).foregroundStyle(.secondary)
            if replace {
                Text("The current style and layer name are retained. A changed generation with manual label edits needs an explicit review before replacement.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            TerrainVectorRecipeActions(run: run, progress: "Reading elevation and stitching contours…",
                                       replace: replace, canRun: !documentLocked && options != nil,
                                       canAdd: !documentLocked && (replace || !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty),
                                       start: { if let options { run.run(.contours(options), in: document) } }, add: {
                if run.add(to: document, name: name, action: replace ? "Regenerate Contours" : "Generate Contours") { close() }
            })
        }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
        .onAppear {
            interval = String(sourceInfo.interval); base = String(sourceInfo.base)
            feet = sourceInfo.feet; indexEvery = String(sourceInfo.indexEvery)
            indexOffset = String(sourceInfo.indexOffset); replace = sourceInfo.generated
            if let value = sourceInfo.simplifyToleranceM { simplify = true; tolerance = String(value) }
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
    @IBAction func generateContours(_ sender: Any?) {
        guard let id = state.selectedLayerID else { return }
        showContourGeneration(layerID: id)
    }
    func showContourGeneration(layerID: String) {
        (windowForSheet?.windowController as? MapWindowController)?.showProcessing(.contours, sourceID: layerID)
    }
}
