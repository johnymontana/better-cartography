// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Typed controls over the shared prepare/commit engine API. The rectangle is
/// in processing-grid samples, so changing the canvas never changes the result.
struct ContourSheet: View {
    @Bindable var model: StudioTerrainVectors

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Form {
                if model.generated { Toggle("Replace selected layer data", isOn: $model.draft.replace) }
                if !model.draft.replace { TextField("Layer name", text: $model.name) }
                Picker("Contour units", selection: $model.draft.feet) {
                    Text("Metres").tag(false)
                    Text("International feet").tag(true)
                }
                TextField("Interval", text: $model.draft.interval)
                TextField("Base elevation", text: $model.draft.base)
                TextField("Index every N contours", text: $model.draft.indexEvery)
                TextField("Index level offset", text: $model.draft.indexOffset)
                Toggle("Simplify lines", isOn: $model.draft.simplify)
                if model.draft.simplify { TextField("Tolerance (ground metres)", text: $model.draft.tolerance) }
                Toggle("Use a sample rectangle", isOn: $model.draft.customArea)
                if model.draft.customArea {
                    HStack { TextField("Column", text: $model.draft.column); TextField("Row", text: $model.draft.row) }
                    HStack { TextField("Width", text: $model.draft.width); TextField("Height", text: $model.draft.height) }
                }
            }
            Text("The full processing grid is \(model.grid) samples. Contours use original physical elevation. Missing areas remain gaps. Index contours receive a heavier stroke.")
                .font(.caption).foregroundStyle(.secondary)
            if model.draft.replace {
                Text("The current style and layer name are retained. A changed generation with manual label edits needs an explicit review before replacement.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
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
