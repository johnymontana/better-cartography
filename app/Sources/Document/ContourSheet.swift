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
    @State private var request = MetadataRequest()
    @State private var control: TerrainOperationControl?
    @State private var error: String?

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
                if sourceInfo.generated { Toggle("Replace selected layer data", isOn: $replace) }
                if !replace { TextField("Layer name", text: $name) }
                Picker("Contour units", selection: $feet) {
                    Text("Metres").tag(false)
                    Text("International feet").tag(true)
                }
                TextField("Interval", text: $interval)
                TextField("Base elevation", text: $base)
                TextField("Index every N contours", text: $indexEvery)
                TextField("Index level offset", text: $indexOffset)
                Toggle("Simplify lines", isOn: $simplify)
                if simplify { TextField("Tolerance (ground metres)", text: $tolerance) }
                Toggle("Use a sample rectangle", isOn: $customArea)
                if customArea {
                    HStack { TextField("Column", text: $column); TextField("Row", text: $row) }
                    HStack { TextField("Width", text: $width); TextField("Height", text: $height) }
                }
            }.disabled(request.isLoading)
            Text("The full processing grid is \(sourceInfo.width) × \(sourceInfo.height) samples. Contours use original physical elevation; missing areas remain gaps. Index contours receive a heavier stroke.")
                .font(.caption).foregroundStyle(.secondary)
            if replace {
                Text("The current style and layer name are retained. A changed generation with manual label edits needs an explicit review before replacement.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                if request.isLoading {
                    ProgressView().controlSize(.small)
                    Text("Reading elevation and stitching contours…")
                }
                Spacer()
                Button("Cancel") { cancel(); close() }.keyboardShortcut(.cancelAction)
                Button(replace ? "Regenerate" : "Generate", action: generate)
                    .keyboardShortcut(.defaultAction)
                    .disabled(options == nil || request.isLoading || (!replace && name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
            }
        }.padding(24).frame(width: 560)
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
        .onDisappear { cancel() }
    }
    private func cancel() { control?.cancel(); control = nil; request.cancel() }
    private func generate() {
        guard let options, !document.terrainRequests.isClosed else { return }
        error = nil
        do {
            let control = try TerrainOperationControl()
            self.control = control
            guard document.terrainRequests.register(request) else { return }
            let admission = try document.beginNativeEngineEdit()
            try document.engine.setTerrainWritable(writable: !document.isLocked)
            let operation = try document.engine.beginContours(options: options, control: control)
            request.start(nativeAdmission: admission, cancelPreparation: { control.cancel() }, prepare: { try operation.prepare() }, apply: { prepared in
                do {
                    guard !document.terrainRequests.isClosed else { return }
                    try document.engine.setTerrainWritable(writable: !document.isLocked)
                    let layer = try document.engine.commitPreparedContours(prepared: prepared, name: name)
                    document.registerEngineUndo(actionName: replace ? "Regenerate Contours" : "Generate Contours")
                    document.changed()
                    document.state.selectedLayerIDs = [layer.id]
                    close()
                } catch { self.error = error.localizedDescription }
            }, failure: { error = $0.localizedDescription })
        } catch { self.error = error.localizedDescription }
    }
}

extension MapDocument {
    @IBAction func generateContours(_ sender: Any?) {
        guard let id = state.selectedLayerID else { return }
        showContourGeneration(layerID: id)
    }
    func showContourGeneration(layerID: String) {
        guard !isLocked, let presenter = windowForSheet?.contentViewController else { return }
        do {
            let info = try engine.contourSourceInfo(layerId: layerID)
            weak var controller: NSViewController?
            let sheet = NSHostingController(rootView: ContourSheet(document: self, sourceID: layerID, sourceInfo: info) { controller?.dismiss(nil) })
            controller = sheet
            sheet.sizingOptions = .preferredContentSize
            presenter.presentAsSheet(sheet)
        } catch { presentError(error) }
    }
}
