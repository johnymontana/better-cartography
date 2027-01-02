// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Controls edit authored choices. Both passes are returned with the same
/// registered surface, so changing the viewing angle never rotates the light.
@MainActor
struct StudioSurfaceAppearance: View {
    let model: StudioSceneModel
    let scene: TerrainSceneSummary

    @State private var loaded: Snapshot?
    @State private var error: String?

    private struct Snapshot {
        let id: String
        let owner: DocumentLifecycleControl
        let info: SceneAppearanceInfo
    }

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 10) {
                if let loaded, loaded.id == scene.sceneId {
                    controls(loaded)
                        .disabled(!scene.sourceCurrent || model.document.isLocked)
                    ForEach(loaded.info.warnings, id: \.self) { warning in
                        Label(warning, systemImage: "exclamationmark.triangle")
                            .font(.callout).fixedSize(horizontal: false, vertical: true)
                    }
                }
                if let error {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                    Button("Reload Appearance", action: refresh)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(6)
        } label: {
            Label("Surface", systemImage: "paintpalette")
        }
        .onChange(of: scene.sceneId, initial: true) { refresh() }
        .onChange(of: model.catalog?.revision) { refresh() }
    }

    @ViewBuilder
    private func controls(_ snapshot: Snapshot) -> some View {
        let info = snapshot.info
        Picker("Elevation tint", selection: Binding(get: { info.palette }, set: { value in
            let reset = value == "original"
            commit(snapshot, palette: value, shaded: reset || info.shaded,
                   layer: reset ? nil : info.waterLayerId, visible: !reset && info.waterVisible)
        })) {
            Text("Original preview").tag("original")
            Text("Linked to Map").tag("linked")
            Text("Alpine").tag("alpine")
            Text("Parchment").tag("parchment")
        }
        if info.palette == "original" {
            Text("Choose a linked or local tint to compare relief and add lake color.")
                .font(.callout).foregroundStyle(.secondary)
        } else {
            Text(info.palette == "linked"
                 ? "Follows tint and lighting changes in Map."
                 : "Only this scene uses this tint. Lighting follows Map.")
                .font(.callout).foregroundStyle(.secondary)
            Picker("Texture", selection: Binding(get: { info.shaded }, set: { value in
                commit(snapshot, palette: info.palette, shaded: value,
                       layer: info.waterLayerId, visible: info.waterVisible)
            })) {
                Text("Baked relief").tag(true)
                Text("Unshaded").tag(false)
            }
            .pickerStyle(.segmented)
            .help("Unshaded color has no hillshade and can be relit in Blender.")
            Divider()
            Picker("Water source", selection: Binding(get: { info.waterLayerId ?? "" }, set: { id in
                commit(snapshot, palette: info.palette, shaded: info.shaded,
                       layer: id.isEmpty ? nil : id, visible: !id.isEmpty && info.waterVisible)
            })) {
                Text("None").tag("")
                if let id = info.waterLayerId, !info.candidates.contains(where: { $0.layerId == id }) {
                    Text("Missing layer").tag(id)
                }
                ForEach(info.candidates, id: \.layerId) { source in
                    Text(info.candidates.filter { $0.name == source.name }.count > 1
                         ? "\(source.name) · \(source.layerId.prefix(8))" : source.name).tag(source.layerId)
                }
            }
            if info.candidates.isEmpty {
                Text("Import a polygon layer in Map to add water.")
                    .font(.callout).foregroundStyle(.secondary)
            } else {
                Text("Choose a polygon layer. Studio checks its geometry when it draws the lake fill.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            Toggle("Fill lakes", isOn: Binding(get: { info.waterVisible }, set: { value in
                commit(snapshot, palette: info.palette, shaded: info.shaded,
                       layer: info.waterLayerId, visible: value)
            }))
            .disabled(info.waterLayerId == nil)
            .help("Uses polygon coverage for color. Lake elevations stay as measured.")
        }
    }

    private func refresh() {
        error = nil
        let engine = model.document.engine
        let owner = engine.documentLifecycleControl()
        do {
            let info = try engine.sceneAppearance(sceneId: scene.sceneId)
            guard !owner.isClosed(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId() else {
                throw EngineError.Failed(message: "Reopen Surface to inspect this document.")
            }
            loaded = Snapshot(id: scene.sceneId, owner: owner, info: info)
        } catch {
            loaded = nil
            self.error = TerrainEditorError.message(error)
        }
    }

    private func commit(_ snapshot: Snapshot, palette: String, shaded: Bool, layer: String?, visible: Bool) {
        guard model.active, model.selection == snapshot.id else { return }
        let changed = model.document.performScopedEngineEdit(
            "Change Scene Appearance", expectedHistory: snapshot.owner,
            onError: { error = TerrainEditorError.message($0) }
        ) { engine, _ in
            guard !model.document.isLocked,
                  snapshot.owner.incarnationId() == engine.documentLifecycleControl().incarnationId() else {
                throw EngineError.Failed(message: "The document is locked or has been replaced.")
            }
            return try engine.setSceneAppearance(sceneId: snapshot.id, palette: palette, shaded: shaded,
                waterLayerId: layer, waterVisible: visible, expectedRevision: snapshot.info.revision)
        }
        if changed { model.refresh() }
    }
}
