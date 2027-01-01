// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI

/// Typed controls for the shared prepared-generation API, using processing cells.
struct TerrainClassSheet: View {
    @Bindable var model: StudioTerrainVectors

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Form {
                if model.generated { Toggle("Replace selected layer data", isOn: $model.draft.replace) }
                if !model.draft.replace { TextField("Layer name", text: $model.name) }
                Picker("Physical measurement", selection: Binding(get: { model.draft.aspect }, set: { value in
                    guard value != model.draft.aspect else { return }
                    model.draft.aspect = value
                    model.draft.boundaries = value ? TerrainClassPlan.aspect.boundaries : TerrainClassPlan.slope.boundaries
                })) {
                    Text("Slope").tag(false)
                    Text("Aspect").tag(true)
                }
                TextField(model.draft.aspect ? "Range starts (degrees)" : "Range boundaries (degrees)", text: $model.draft.boundaries)
                Toggle("Use a cell rectangle", isOn: $model.draft.customArea)
                if model.draft.customArea {
                    HStack { TextField("Column", text: $model.draft.column); TextField("Row", text: $model.draft.row) }
                    HStack { TextField("Width", text: $model.draft.width); TextField("Height", text: $model.draft.height) }
                }
            }
            Text(model.draft.aspect
                 ? "Aspect is downhill, clockwise from grid north. The final range wraps to the first. Flat ground has a separate class."
                 : "Slope ranges must cover 0–90°. Each starts at its lower boundary. Only the final range includes its upper boundary.")
                .font(.caption).foregroundStyle(.secondary)
            Text("The processing grid is \(model.grid) cells. Polygons use physical elevation and exact cell edges. Missing neighborhoods remain gaps. Shading exaggeration does not affect classes.")
                .font(.caption).foregroundStyle(.secondary)
            if let review = model.guidance {
                Text(review.evidence).font(.caption)
                Text("Check the key and gaps at reading scale. These classes cannot establish route safety.")
                    .font(.callout)
            } else if model.draft.boundaries.components(separatedBy: ",").count > (model.draft.aspect ? 8 : 6) {
                Text("The default colours repeat at this many classes. Check the symbols and key before sharing.")
                    .font(.callout)
            }
            if model.draft.replace {
                Text("Current styling and the layer name are retained. Changed settings with manual label edits require review before replacement.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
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
