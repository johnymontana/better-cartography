// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Scene selection belongs to this window. All persisted values come from the
/// engine, including the surface binding and the default crop and style scale.
@MainActor @Observable
final class StudioSceneModel {
    let document: MapDocument
    private(set) var catalog: TerrainSceneCatalog?
    private var catalogOwner: DocumentLifecycleControl?
    private(set) var loadError: String?
    var selection: String?
    var viewing = false
    // The viewport owns its render. A hidden window must be able to cancel
    // it immediately, before SwiftUI tears down the outgoing view.
    @ObservationIgnored weak var activePreview: StudioPreviewModel?
    var editor: StudioSceneEditor?
    private var resume: (name: String, owner: DocumentLifecycleControl)?
    private(set) var active = false

    init(document: MapDocument) { self.document = document }

    var preventsEdits: Bool { document.isLocked || catalog?.editBlocker != nil }
    var scenes: [TerrainSceneSummary] { catalog?.scenes ?? [] }
    var selected: TerrainSceneSummary? { scenes.first { $0.sceneId == selection } }

    func activate() {
        active = true
        refresh()
        if let resume {
            if resume.owner.incarnationId() == document.engine.documentLifecycleControl().incarnationId() {
                begin()
            } else { self.resume = nil }
        }
    }

    func deactivate() {
        activePreview?.stop()
        activePreview = nil
        active = false
    }

    func refresh() {
        guard active else { return }
        do {
            let owner = document.engine.documentLifecycleControl()
            let snapshot = try document.engine.terrainScenes()
            guard !owner.isClosed(), owner.incarnationId() == document.engine.documentLifecycleControl().incarnationId() else {
                throw EngineError.Failed(message: "The document changed. Reload 3D Scenes.")
            }
            catalogOwner = owner
            catalog = snapshot
            loadError = nil
            if selected == nil { selection = scenes.first?.sceneId }
        } catch {
            catalog = nil
            catalogOwner = nil
            loadError = TerrainEditorError.message(error)
        }
    }

    func begin(renaming scene: TerrainSceneSummary? = nil, name: String = "") {
        guard active, !preventsEdits, editor == nil, let catalog, let catalogOwner else { return }
        let pending = resume
        resume = nil
        let sameOwner = pending?.owner.incarnationId() == catalogOwner.incarnationId()
        let title = sameOwner ? pending?.name ?? name : name
        editor = StudioSceneEditor(catalog: catalog, owner: catalogOwner, scene: scene,
                                   preferredLayer: document.state.selectedLayerID, name: title)
    }

    /// Preserve the raw name through the detour to Geoprocessing. Only a
    /// deliberate return to the same document can present a fresh choice.
    func parkForIntake(_ draft: StudioSceneEditor) {
        guard editor === draft, draft.sceneID == nil else { return }
        resume = (draft.name, draft.owner)
        editor = nil
    }

    var needsIntake: Bool { resume != nil }

    func commit(_ draft: StudioSceneEditor) {
        guard active, editor === draft else { return }
        var resultID = draft.sceneID
        let changed = document.performScopedEngineEdit(
            draft.sceneID == nil ? "Create 3D Scene" : "Rename 3D Scene",
            expectedHistory: draft.owner, onError: { draft.error = TerrainEditorError.message($0) }
        ) { engine, _ in
            guard !self.document.isLocked else {
                throw EngineError.Failed(message: "Unlock this document before editing scenes.")
            }
            guard draft.owner.incarnationId() == engine.documentLifecycleControl().incarnationId() else {
                throw EngineError.Failed(message: "The document was replaced. Reopen 3D Scenes.")
            }
            if let id = draft.sceneID {
                return try engine.renameTerrainScene(sceneId: id, name: draft.name,
                                                     expectedRevision: draft.revision)
            }
            guard let source = draft.source else {
                throw EngineError.Failed(message: "Select prepared terrain first.")
            }
            let created = try engine.createTerrainScene(layerId: source.layerId, name: draft.name,
                crop: draft.coverage.crop(in: source.extent), styleScaleDenominator: draft.coverage.denominator(),
                expectedRevision: draft.revision)
            resultID = created.sceneId
            return true
        }
        guard changed else { return }
        selection = resultID
        editor = nil
        refresh()
    }
}

/// A sheet never silently retargets a different source on a document refresh.
@MainActor @Observable
final class StudioSceneEditor: Identifiable {
    let owner: DocumentLifecycleControl
    let revision: UInt64
    let sources: [TerrainSceneSource]
    let sceneID: String?
    let initialName: String?
    var name: String
    var sourceID: String {
        didSet {
            if sourceID != oldValue { coverage = StudioSceneInput(); error = nil }
        }
    }
    var coverage = StudioSceneInput()
    var error: String?
    var source: TerrainSceneSource? { sources.first { $0.layerId == sourceID } }

    init(catalog: TerrainSceneCatalog, owner: DocumentLifecycleControl, scene: TerrainSceneSummary?,
         preferredLayer: String?, name: String) {
        self.owner = owner
        revision = catalog.revision
        sources = catalog.sources
        sceneID = scene?.sceneId
        initialName = scene?.name
        self.name = scene?.name ?? name
        sourceID = catalog.sources.first { $0.layerId == preferredLayer }?.layerId
            ?? catalog.sources.first?.layerId ?? ""
    }
}

/// Empty fields retain the exact engine defaults, including fractional
/// coordinates. Keep the original text for correction after a rejected edit.
struct StudioSceneInput {
    var minX = "", maxX = "", minY = "", maxY = "", scale = ""
    var customized: Bool { [minX, maxX, minY, maxY, scale].contains { !$0.isEmpty } }

    private func parse(_ text: String, _ title: String) throws -> Double? {
        let input = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !input.isEmpty else { return nil }
        guard let value = Double(input), value.isFinite else {
            throw EngineError.Failed(message: "Enter a finite number for \(title).")
        }
        return value
    }

    func crop(in full: TerrainSceneExtent) throws -> TerrainSceneExtent? {
        let x0 = try parse(minX, "minimum easting"), x1 = try parse(maxX, "maximum easting")
        let y0 = try parse(minY, "minimum northing"), y1 = try parse(maxY, "maximum northing")
        guard x0 != nil || x1 != nil || y0 != nil || y1 != nil else { return nil }
        return TerrainSceneExtent(minX: x0 ?? full.minX, minY: y0 ?? full.minY,
                                  maxX: x1 ?? full.maxX, maxY: y1 ?? full.maxY)
    }

    func denominator() throws -> Double? { try parse(scale, "the style scale denominator") }
}

@MainActor
struct StudioScenes: View {
    @Bindable var model: StudioSceneModel
    let showMap: () -> Void
    let importTerrain: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Button("Show Map", systemImage: "chevron.backward", action: showMap)
                Spacer()
                VerifyArtistKitButton(engine: model.document.engine)
                StudioSceneCompatibility(model: model)
                Button("New 3D Scene…", systemImage: "plus") { model.begin() }
                    .disabled(model.catalog == nil || model.preventsEdits)
            }.padding(12)
            if let reason = model.catalog?.editBlocker {
                Label(reason, systemImage: "lock.shield")
                    .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 14).padding(.bottom, 10)
            }
            Divider()
            HStack(spacing: 0) {
                VStack(alignment: .leading) {
                    Label("3D Scenes", systemImage: "cube").font(.headline).padding([.horizontal, .top])
                    List(selection: $model.selection) {
                        ForEach(model.scenes, id: \.sceneId) { scene in
                            Label(scene.name, systemImage: scene.sourceCurrent ? "mountain.2" : "exclamationmark.triangle")
                                .tag(scene.sceneId).help(scene.name)
                        }
                    }.listStyle(.sidebar).accessibilityLabel("3D Scenes")
                    if let selected = model.selected {
                        StudioFeatureRepair(model: model, scene: selected)
                            .id(selected.sceneId)
                            .padding(.bottom, 10)
                    }
                }.frame(width: 232)
                Divider()
                if let error = model.loadError {
                    ContentUnavailableView {
                        Label("Couldn’t read scenes", systemImage: "exclamationmark.triangle")
                    } description: { Text(error) } actions: { Button("Retry") { model.refresh() } }
                } else if let scene = model.selected {
                    VStack(spacing: 0) {
                        HStack {
                            Picker("Scene workspace", selection: $model.viewing) {
                                Text("Summary & Surface").tag(false)
                                Text("View").tag(true)
                            }.pickerStyle(.segmented).labelsHidden().frame(maxWidth: 288)
                            Spacer()
                        }.padding(.horizontal, 16).padding(.top, 10)
                        HStack {
                            StudioSceneFeatures(model: model, scene: scene)
                            StudioSceneProfiles(model: model, scene: scene)
                            StudioSceneLinks(model: model, scene: scene)
                            Spacer()
                        }.padding(.horizontal, 16).padding(.top, 10)
                        if model.viewing, model.active, scene.sourceCurrent, let catalog = model.catalog {
                            StudioScenePreview(model: model, scene: scene, revision: catalog.revision)
                                .id("\(scene.sceneId)-\(model.document.engine.documentLifecycleControl().incarnationId())")
                        } else {
                            summary(scene)
                        }
                    }
                } else {
                    ContentUnavailableView("Select or create a 3D scene", systemImage: "cube",
                        description: Text("Use a prepared terrain layer. A scene can be saved without creating a page."))
                }
            }
        }
        .onChange(of: model.document.state.refreshGeneration) { model.refresh() }
        .sheet(item: $model.editor, onDismiss: {
            if model.needsIntake { importTerrain() }
        }) { draft in
            StudioSceneSheet(model: model, draft: draft)
        }
    }

    private func summary(_ scene: TerrainSceneSummary) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    Text(scene.name).font(.title2).textSelection(.enabled)
                    Spacer()
                    Button("Rename…") { model.begin(renaming: scene) }
                }
                if !scene.sourceCurrent {
                    Label("The prepared terrain changed or is missing. The original source link is retained.",
                          systemImage: "exclamationmark.triangle")
                }
                if scene.usesLinkedFiles {
                    Text("This scene uses external files. Prepare the terrain offline in Map for an independent copy.")
                }
                GroupBox("Scene summary") {
                    VStack(alignment: .leading, spacing: 8) {
                        SceneProperty("Terrain", value: scene.layerName ?? "Missing terrain")
                        SceneProperty("Project CRS", value: scene.projectCrs)
                        SceneProperty("Elevation units", value: "Metres")
                        StudioSceneCoverage(crs: scene.gridCrs, crop: scene.crop, scale: scene.styleScaleDenominator)
                        SceneProperty("Revision", value: String(scene.revision))
                    }.padding(6)
                    .accessibilityElement(children: .contain)
                }
                if model.active, scene.sourceCurrent, let catalog = model.catalog {
                    StudioSurfaceAppearance(model: model, scene: scene)
                    GroupBox {
                        StudioSceneSurface(document: model.document, sceneID: scene.sceneId, revision: catalog.revision)
                            .id("\(scene.sceneId)-\(catalog.revision)")
                            .padding(6)
                    }
                }
                DisclosureGroup("Identifiers") {
                    VStack(alignment: .leading) {
                        SceneProperty("Scene", value: scene.sceneId)
                        SceneProperty("Source layer", value: scene.layerId)
                    }.textSelection(.enabled).font(.callout)
                    .accessibilityElement(children: .contain)
                }
                Text("Use Publish to review delivery settings. Return to Map for drawing and map tools.")
                    .foregroundStyle(.secondary)
                Text("Project Copy checks managed assets and saves a separate editable project.")
                    .font(.callout).foregroundStyle(.secondary)
            }.frame(maxWidth: 600, alignment: .leading).padding(20)
        }.frame(maxWidth: .infinity)
    }
}

/// Keep each value paired with its own label when VoiceOver navigates
/// adjacent static rows inside the summary or the Identifiers disclosure.
private struct SceneProperty: View {
    let label: LocalizedStringKey
    let value: String

    init(_ label: LocalizedStringKey, value: String) {
        self.label = label
        self.value = value
    }

    var body: some View {
        LabeledContent(label, value: value)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(label))
            .accessibilityValue(Text(verbatim: value))
    }
}

private struct StudioSceneCoverage: View {
    let crs: String
    let crop: TerrainSceneExtent
    let scale: Double

    var body: some View {
        Group {
            SceneProperty("Terrain grid", value: crs).lineLimit(2).help(crs)
            SceneProperty("Easting (m)", value: "\(crop.minX.formatted()) – \(crop.maxX.formatted())")
            SceneProperty("Northing (m)", value: "\(crop.minY.formatted()) – \(crop.maxY.formatted())")
            SceneProperty("Style scale", value: "1 ∶ \(scale.formatted())")
        }.monospacedDigit()
    }
}

@MainActor
private struct StudioSceneSheet: View {
    let model: StudioSceneModel
    @Bindable var draft: StudioSceneEditor
    @FocusState private var editingName: Bool
    @State private var customizing = false

    var body: some View {
        let creating = draft.sceneID == nil
        let name = draft.name.trimmingCharacters(in: .whitespacesAndNewlines)
        let locked = creating && model.document.state.isLocked(draft.sourceID)
        VStack(alignment: .leading, spacing: 14) {
            Text(creating ? "New 3D Scene" : "Rename 3D Scene").font(.headline)
            TextField("Scene name", text: $draft.name).focused($editingName)
            if creating {
                ViewThatFits(in: .vertical) {
                    sourceOptions
                    ScrollView { sourceOptions }.scrollBounceBehavior(.basedOnSize).frame(height: 290)
                }.frame(maxHeight: 290).fixedSize(horizontal: false, vertical: true)
            }
            if let error = draft.error {
                TerrainDiagnosticsView(messages: [error], maximumHeight: 58).foregroundStyle(.red)
            }
            HStack {
                Spacer()
                Button("Cancel") { model.editor = nil }.keyboardShortcut(.cancelAction)
                Button(creating ? "Create Scene" : "Rename") { model.commit(draft) }
                    .keyboardShortcut(.defaultAction)
                    .disabled(name.isEmpty || name == draft.initialName || (creating && draft.source == nil) || locked)
            }
        }.padding(20).frame(width: 450)
        .onAppear { editingName = true }
    }

    private var sourceOptions: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let source = draft.source {
                Picker("Prepared terrain", selection: $draft.sourceID) {
                    ForEach(draft.sources, id: \.layerId) { item in
                        Text(item.name).tag(item.layerId)
                    }
                }
                SceneProperty("Elevation units", value: "Metres")
                StudioSceneCoverage(crs: source.gridCrs, crop: source.extent, scale: source.styleScaleDenominator)
                DisclosureGroup(draft.coverage.customized ? "Custom crop or scale" : "Customize crop and style scale",
                                isExpanded: $customizing) {
                    StudioSceneFields(input: $draft.coverage, source: source)
                }
                if model.scenes.isEmpty {
                    Text("Older versions can’t open maps with scenes. To keep the original, cancel and choose File › Duplicate first.")
                        .font(.callout).foregroundStyle(.secondary)
                }
                if source.usesLinkedFiles {
                    Text("External files required. Prepare the terrain offline in Map for an independent copy.")
                }
                if model.document.state.isLocked(draft.sourceID) { Text("Choose an unlocked source or unlock its layer in Map.") }
            } else {
                Text("No prepared terrain is available. Unlock a terrain layer in Map or import elevation data.")
                Button("Import Terrain…") { model.parkForIntake(draft) }
            }
        }.fixedSize(horizontal: false, vertical: true)
    }
}

private struct StudioSceneFields: View {
    @Binding var input: StudioSceneInput
    let source: TerrainSceneSource

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Use grid metres. Leave any field blank to keep its default.").font(.caption)
            HStack {
                field("Minimum easting", $input.minX, source.extent.minX)
                field("Maximum easting", $input.maxX, source.extent.maxX)
            }
            HStack {
                field("Minimum northing", $input.minY, source.extent.minY)
                field("Maximum northing", $input.maxY, source.extent.maxY)
            }
            HStack(alignment: .bottom) {
                field("Style scale denominator", $input.scale, source.styleScaleDenominator)
                Button("Reset") { input = StudioSceneInput() }
            }
        }.padding(.top, 6)
    }

    private func field(_ title: String, _ value: Binding<String>, _ fallback: Double) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.caption)
            TextField(title, text: value, prompt: Text(String(fallback))).monospacedDigit()
        }
    }
}
