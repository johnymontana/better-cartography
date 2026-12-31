// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

@MainActor
struct StudioSceneFeatures: View {
    let model: StudioSceneModel
    let scene: TerrainSceneSummary
    @State private var showing = false

    var body: some View {
        Button("Scene Layers…", systemImage: "square.3.layers.3d") { showing = true }
            .fixedSize()
            .sheet(isPresented: $showing) {
                SceneFeatureSheet(model: model, sceneID: scene.sceneId)
            }
    }
}

struct SceneFeatureInput {
    var source = ""
    var column = ""
    var key = ""
    var mode = "ground"
    var metres = ""

    var height: SceneFeatureHeight? {
        if mode == "ground" { return .ground }
        guard let z = Double(metres), z.isFinite, abs(z) <= 100_000 else { return nil }
        switch mode {
        case "relative": return .relative(metres: z)
        case "absolute": return .absolute(metres: z)
        default: return nil
        }
    }

    var addition: SceneFeatureAction? {
        guard let height, !source.isEmpty, !column.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              column.lowercased() != "rowid", !key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else { return nil }
        return .add(layerId: source, keyColumn: column, key: key, height: height)
    }
}

@MainActor
private struct SceneFeatureSheet: View {
    let model: StudioSceneModel
    let sceneID: String
    @State private var input = SceneFeatureInput()
    @State private var catalog: SceneFeatureCatalog?
    @State private var owner: DocumentLifecycleControl?
    @State private var selection: String?
    @State private var error: String?
    @Environment(\.dismiss) private var dismiss

    private var selected: SceneFeatureSummary? {
        catalog?.features.first { $0.featureId == selection }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Scene Layers").font(.title2.bold())
            Text("Changes affect this scene only. Areas drape over terrain. Routes follow the surface between vertices.")
                .foregroundStyle(.secondary)
            HStack(alignment: .top, spacing: 16) {
                VStack(alignment: .leading) {
                    List(selection: $selection) {
                        ForEach(catalog?.features ?? [], id: \.featureId) { item in
                            row(item).tag(item.featureId)
                        }
                    }
                    .accessibilityLabel("Scene features in drawing order")
                    .overlay {
                        if catalog?.features.isEmpty == true {
                            ContentUnavailableView("No features yet", systemImage: "mappin.and.ellipse")
                        }
                    }
                    HStack {
                        Button("Add Feature", systemImage: "plus") {
                            selection = nil
                            input = SceneFeatureInput()
                        }
                        Spacer()
                        if let item = selected {
                            Button("Remove", role: .destructive) {
                                commit(.remove(featureId: item.featureId))
                            }
                        }
                    }
                }.frame(width: 252)
                Divider()
                VStack(alignment: .leading, spacing: 12) {
                    if let feature = selected {
                        existing(feature)
                    } else {
                        source
                    }
                    Divider()
                    heightEditor
                    Spacer()
                    if let feature = selected {
                        Button("Apply Height") {
                            if let height = input.height { commit(.height(featureId: feature.featureId, height: height)) }
                        }.disabled(input.height == nil || feature.role == "Area" || feature.suppressed)
                    } else {
                        Button("Add to Scene") {
                            if let action = input.addition { commit(action) }
                        }.disabled(input.addition == nil)
                    }
                }
            }
            .frame(height: 318)
            .disabled(model.document.isLocked || catalog == nil)
            Text("Draft symbols use map colors at the scene scale. Complex styles, labels and line widths are simplified.")
                .font(.callout).foregroundStyle(.secondary)
            if let error {
                HStack {
                    Text(error).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button("Reload", action: reload)
                }
            }
            HStack {
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
        }
        .padding(20).frame(width: 682)
        .onAppear(perform: reload)
        .onChange(of: selection) { loadFields() }
    }

    private func row(_ item: SceneFeatureSummary) -> some View {
        HStack {
            Image(systemName: item.visible && !item.suppressed ? "eye" : "eye.slash")
                .accessibilityLabel(item.visible && !item.suppressed ? "Visible" : "Hidden")
            VStack(alignment: .leading) {
                Text(item.key).lineLimit(1)
                Text("\(item.role) · \(layerName(item.layerId))").font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private var source: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("Map layer", selection: $input.source) {
                Text("Choose table…").tag("")
                ForEach(catalog?.candidates ?? [], id: \.layerId) { layer in
                    Text("\(layer.name) · \(layer.layerId.prefix(8))").tag(layer.layerId)
                }
            }
            TextField("Unique field", text: $input.column)
            TextField("Feature key", text: $input.key)
            if let choice = CanvasSelection.current(model.document.state, table: nil),
               choice.ids.count == 1, let row = choice.ids.first {
                Button("Use Selected Map Feature") { readSelection(choice.layer, row) }
            }
            Text("Use a persistent value from a unique column. Row numbers cannot be linked.")
                .font(.callout).foregroundStyle(.secondary)
        }
    }

    @ViewBuilder private func existing(_ feature: SceneFeatureSummary) -> some View {
        Text("\(layerName(feature.layerId)) · \(feature.keyColumn) = \(feature.key)").font(.headline)
        if feature.suppressed {
            Text("Suppressed during link review. Review the source before using this feature.")
        } else {
            Toggle("Visible in this scene", isOn: Binding(get: { feature.visible }, set: {
                commit(.visible(featureId: feature.featureId, visible: $0))
            }))
        }
        if let catalog, let index = catalog.features.firstIndex(where: { $0.featureId == feature.featureId }) {
            HStack {
                Button("Move Earlier", systemImage: "arrow.up") {
                    commit(.move(featureId: feature.featureId, index: UInt32(index - 1)))
                }.disabled(index == 0)
                Button("Move Later", systemImage: "arrow.down") {
                    commit(.move(featureId: feature.featureId, index: UInt32(index + 1)))
                }.disabled(index + 1 == catalog.features.count)
            }
        }
    }

    private var heightEditor: some View {
        VStack(alignment: .leading) {
            Picker("Elevation", selection: $input.mode) {
                Text("Ground").tag("ground")
                Text("Relative").tag("relative")
                Text("Absolute").tag("absolute")
            }.pickerStyle(.segmented).disabled(selected?.role == "Area")
            if input.mode != "ground" {
                TextField(input.mode == "relative" ? "Offset from terrain (m)" : "Height in terrain datum (m)",
                          text: $input.metres)
                if input.height == nil {
                    Text("Enter a finite number of metres within ±100,000.").foregroundStyle(.orange)
                }
            }
        }
    }

    private func layerName(_ id: String) -> String {
        catalog?.candidates.first { $0.layerId == id }?.name ?? "Missing layer"
    }

    private func loadFields() {
        guard let item = selected else { input = SceneFeatureInput(); return }
        input = SceneFeatureInput(source: item.layerId, column: item.keyColumn, key: item.key,
                                  mode: item.mode, metres: String(item.metres))
    }

    private func readSelection(_ layer: String, _ row: Int64) {
        do {
            let info = try RepresentationInspection.decode(
                model.document.engine.featureGeometryInspectRow(layerId: layer, rowid: row, frameId: nil))
            guard let column = info.keyColumn, info.revision == catalog?.revision,
                  catalog?.candidates.contains(where: { $0.layerId == layer }) == true else {
                throw EngineError.Failed(message: "This selection has no current stable key. Enter a unique field and value.")
            }
            input = SceneFeatureInput(source: layer, column: column, key: info.key)
            error = nil
        } catch { self.error = TerrainEditorError.message(error) }
    }

    private func reload() {
        do {
            let engine = model.document.engine
            guard model.active, model.selection == sceneID else {
                throw EngineError.Failed(message: "Reopen Scene Layers for the selected scene.")
            }
            owner = engine.documentLifecycleControl()
            catalog = try engine.sceneFeatures(sceneId: sceneID)
            if selected == nil { selection = nil }
            loadFields()
            error = nil
        } catch {
            catalog = nil
            self.error = TerrainEditorError.message(error)
        }
    }

    private func commit(_ edit: SceneFeatureAction) {
        guard let owner, let catalog else { return }
        error = nil
        let changed = model.document.performScopedEngineEdit("Edit Scene Layers", expectedHistory: owner,
            onError: { error = TerrainEditorError.message($0) }) { engine, _ in
            guard model.active, model.selection == sceneID, !model.document.isLocked,
                  !owner.isClosed(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId() else {
                throw EngineError.Failed(message: "The document changed. Reopen Scene Layers.")
            }
            return try engine.editSceneFeature(sceneId: sceneID, edit: edit, expectedRevision: catalog.revision)
        }
        if changed {
            model.refresh()
            reload()
            if case .add = edit { selection = self.catalog?.features.last?.featureId }
        }
    }
}
