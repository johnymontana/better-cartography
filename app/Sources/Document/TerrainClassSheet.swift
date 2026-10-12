// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Typed controls for the shared prepared-generation API, using processing cells.
struct TerrainClassSheet: View {
    let document: MapDocument
    let sourceID: String
    let sourceInfo: ClassSourceInfo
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
    @State private var request = MetadataRequest()
    @State private var control: TerrainOperationControl?
    @State private var error: String?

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
            Form {
                if sourceInfo.generated { Toggle("Replace selected layer data", isOn: $replace) }
                if !replace { TextField("Layer name", text: $name) }
                Picker("Physical measurement", selection: Binding(get: { aspect }, set: { value in
                    aspect = value
                    boundaries = value ? "22.5, 67.5, 112.5, 157.5, 202.5, 247.5, 292.5, 337.5" : "0, 5, 15, 30, 45, 90"
                })) {
                    Text("Slope").tag(false)
                    Text("Aspect").tag(true)
                }
                TextField(aspect ? "Range starts (degrees)" : "Range boundaries (degrees)", text: $boundaries)
                Toggle("Use a cell rectangle", isOn: $customArea)
                if customArea {
                    HStack { TextField("Column", text: $column); TextField("Row", text: $row) }
                    HStack { TextField("Width", text: $width); TextField("Height", text: $height) }
                }
            }.disabled(request.isLoading)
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
            if let error {
                TerrainDiagnosticsView(messages: [error], maximumHeight: 100)
                    .foregroundStyle(.red)
            }
            HStack {
                if request.isLoading {
                    ProgressView().controlSize(.small)
                    Text("Reading elevation and joining class boundaries…")
                }
                Spacer()
                Button("Cancel") { cancel(); close() }.keyboardShortcut(.cancelAction)
                Button(replace ? "Regenerate" : "Generate", action: generate)
                    .keyboardShortcut(.defaultAction)
                    .disabled(options == nil || request.isLoading || (!replace && name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
            }
        }.padding(24).frame(width: 600)
        // Match preferredContentSize when an asynchronous failure adds the
        // bounded diagnostic, keeping the title and actions inside the sheet.
        .fixedSize(horizontal: false, vertical: true)
        .onAppear {
            aspect = sourceInfo.kind == .aspect
            boundaries = sourceInfo.boundariesDeg.map { String($0) }.joined(separator: ", ")
            replace = sourceInfo.generated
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
            try document.engine.setTerrainWritable(writable: !document.isLocked)
            let operation = try document.engine.beginClasses(options: options, control: control)
            request.start(cancelPreparation: { control.cancel() }, prepare: { try operation.prepare() }, apply: { prepared in
                do {
                    guard !document.terrainRequests.isClosed else { return }
                    try document.engine.setTerrainWritable(writable: !document.isLocked)
                    let layer = try document.engine.commitPreparedClasses(prepared: prepared, name: name)
                    document.registerEngineUndo(actionName: replace ? "Regenerate Class Polygons" : "Generate Class Polygons")
                    document.changed()
                    document.state.selectedLayerIDs = [layer.id]
                    close()
                } catch { self.error = tableErrorMessage(error) }
            }, failure: { error = tableErrorMessage($0) })
        } catch { self.error = tableErrorMessage(error) }
    }
}

private final class TerrainClassHostingController: NSHostingController<TerrainClassSheet> {
    override func viewDidAppear() {
        super.viewDidAppear()
        // This cancellable sheet must allow AppKit's ordinary document save and
        // close flow; otherwise a modal window vetoes Quit before close runs.
        view.window?.preventsApplicationTerminationWhenModal = false
    }
}

extension MapDocument {
    @IBAction func generateTerrainClasses(_ sender: Any?) {
        guard let id = state.selectedLayerID else { return }
        showTerrainClassGeneration(layerID: id)
    }
    func showTerrainClassGeneration(layerID: String) {
        guard !isLocked, let presenter = windowForSheet?.contentViewController else { return }
        do {
            let info = try engine.classSourceInfo(layerId: layerID)
            weak var controller: NSViewController?
            let sheet = TerrainClassHostingController(rootView: TerrainClassSheet(document: self,
                sourceID: layerID, sourceInfo: info) { controller?.dismiss(nil) })
            controller = sheet
            sheet.sizingOptions = .preferredContentSize
            presenter.presentAsSheet(sheet)
        } catch { presentError(error) }
    }
}
