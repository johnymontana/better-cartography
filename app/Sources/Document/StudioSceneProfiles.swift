// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

extension ProfileLayerChoice {
    /// The transfer review checks visibility, feature height and permissions
    /// for each selection. Reopening an older profile keeps its saved rule.
    var modelChoices: [(mode: String, label: String)] {
        switch role {
        case "Terrain": [("preserve", "Preserve terrain")]
        case "Water": [("omit", "Omit"), ("bake", "Bake as separate water overlay")]
        case "Feature": [("omit", "Omit"), ("preserve", "Preserve ground routes as ribbons")]
        default: [("omit", "Omit")]
        }
    }
}

/// The draft owns a particular catalog revision. Never silently apply a
/// reviewed transfer rule to a replacement scene or a different saved view.
@MainActor @Observable
final class StudioProfileDraft {
    let catalog: SceneProfileCatalog
    let views: [SavedViewSummary]
    let owner: DocumentLifecycleControl
    var profileID = ""
    var name = ""
    var copyName = ""
    var settings: PublishingSettings

    init(catalog: SceneProfileCatalog, views: [SavedViewSummary], owner: DocumentLifecycleControl, id: String?) {
        self.catalog = catalog
        self.views = views
        self.owner = owner
        settings = Self.defaults("model", catalog, views)
        load(id ?? catalog.profiles.first?.profileId ?? "")
    }

    var selected: PublishedSceneProfile? { catalog.profiles.first { $0.profileId == profileID } }
    var needsView: Bool { settings.target == "page" || settings.target == "web" }
    var physical: Bool { settings.target == "page" || settings.target == "relief" }

    func load(_ id: String) {
        profileID = id
        if let profile = selected {
            name = profile.name
            settings = profile.settings
            copyName = name + " copy"
        } else {
            name = ""
            reset("model")
        }
    }

    var layersChanged: Bool {
        Set(settings.layers.map(\.layerId)) != Set(catalog.layers.map(\.layerId))
    }

    func reconcileLayers() {
        let saved = settings.layers
        settings.layers = catalog.layers.map { layer in
            saved.first(where: { $0.layerId == layer.layerId })
                ?? ProfileLayerRule(layerId: layer.layerId, required: layer.role == "Terrain",
                                    mode: layer.role == "Terrain" ? "preserve" : "omit")
        }
    }

    func reset(_ target: String) {
        settings = Self.defaults(target, catalog, views)
    }

    func halveClip() {
        let clip = settings.clip
        let dx = (clip.maxX - clip.minX) / 4
        let dy = (clip.maxY - clip.minY) / 4
        settings.clip = TerrainSceneExtent(minX: clip.minX + dx, minY: clip.minY + dy,
                                           maxX: clip.maxX - dx, maxY: clip.maxY - dy)
    }

    private static func defaults(_ target: String, _ catalog: SceneProfileCatalog, _ views: [SavedViewSummary]) -> PublishingSettings {
        let page = target == "page"
        let relief = target == "relief"
        let defaultView = views.first(where: { $0.isDefault }) ?? views.first
        let rules = catalog.layers.map { layer in
            let terrain = layer.role == "Terrain"
            let mode = terrain ? "preserve" : target == "model" ? "omit" : page ? "bake" : "preserve"
            return ProfileLayerRule(layerId: layer.layerId, required: terrain, mode: mode)
        }
        return PublishingSettings(target: target, viewId: page || target == "web" ? defaultView?.viewId : nil,
            clip: catalog.clip, width: page ? 12 : relief ? 140 : nil, height: page ? 8 : relief ? 210 : nil,
            ppi: page ? 300 : nil, heightFactor: page || relief ? 2 : 1, pivotM: 0,
            finalQuality: false, byteLimit: 268_435_456, triangleLimit: 1_000_000, layers: rules)
    }
}

@MainActor
struct StudioSceneProfiles: View {
    let model: StudioSceneModel
    let scene: TerrainSceneSummary
    @State private var open = false
    @State private var draft: StudioProfileDraft?
    @State private var error: String?
    @State private var deleting = false
    @State private var loadID: UUID?

    var body: some View {
        Button("Publish…") {
            reload()
            open = true
        }
        .sheet(isPresented: $open) {
            VStack(alignment: .leading, spacing: 12) {
                Text("Publish Scene").font(.headline)
                Text(scene.name).foregroundStyle(.secondary)
                if let draft {
                    contents(draft)
                }
                if loadID != nil { ProgressView("Checking scene sources…") }
                if let error {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .fixedSize(horizontal: false, vertical: true).foregroundStyle(.red)
                }
                HStack {
                    Button("Reload") { reload(draft?.profileID) }
                    VerifyArtistKitButton(engine: model.document.engine)
                    Spacer()
                    Button("Done") { open = false }.keyboardShortcut(.cancelAction)
                }
            }.padding(20).frame(width: 638, height: 610)
            .onDisappear { loadID = nil }
        }
    }

    @ViewBuilder private func contents(_ draft: StudioProfileDraft) -> some View {
        @Bindable var draft = draft
        Picker("Profile", selection: Binding(get: { draft.profileID }, set: { draft.load($0); error = nil })) {
            Text("New profile").tag("")
            ForEach(draft.catalog.profiles, id: \.profileId) { profile in
                Text(profile.name + (profile.stale ? " · Review" : "")).tag(profile.profileId)
            }
        }
        if let selected = draft.selected {
            Text(selected.reason ?? "Saved inputs match. Saving settings does not create a delivery.")
                .foregroundStyle(selected.stale ? Color.orange : Color.secondary)
                .fixedSize(horizontal: false, vertical: true)
            DisclosureGroup("Saved dependencies") {
                ScrollView {
                    Text(selected.dependencies.joined(separator: "\n")).font(.callout)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }.frame(maxHeight: 72)
            }
            if draft.settings == selected.settings, draft.name == selected.name,
               model.catalog?.revision == draft.catalog.revision, !draft.owner.isClosed(),
               draft.owner.incarnationId() == model.document.engine.documentLifecycleControl().incarnationId() {
                ScrollView {
                    StudioSceneBuild(model: model, scene: scene, profile: selected, owner: draft.owner)
                        .id(selected.profileId)
                }.frame(maxHeight: 212)
            } else {
                Text("Reload changed sources or save the reviewed settings before building.")
                    .foregroundStyle(.secondary)
            }
        }
        Form {
            TextField("Name", text: $draft.name)
            Picker("Destination", selection: Binding(get: { draft.settings.target }, set: { draft.reset($0) })) {
                Text("3D model · Portable GLB · m").tag("model")
                Text("Page · in").tag("page")
                Text("Web · m").tag("web")
                Text("Relief · mm").tag("relief")
            }
            if draft.settings.target != "relief" {
                Picker("Saved view", selection: Binding(get: { draft.settings.viewId ?? "" }, set: { draft.settings.viewId = $0.isEmpty ? nil : $0 })) {
                    Text(draft.needsView ? "Choose a view…" : "No camera").tag("")
                    ForEach(draft.views, id: \.viewId) { view in Text(view.name).tag(view.viewId) }
                }
                if draft.needsView && draft.views.isEmpty {
                    Text("Save a camera in View before creating this profile.").foregroundStyle(.secondary)
                }
            }
            if draft.physical {
                TextField("Width", value: Binding(get: { draft.settings.width ?? 0 }, set: { draft.settings.width = $0 }), format: .number)
                TextField("Height", value: Binding(get: { draft.settings.height ?? 0 }, set: { draft.settings.height = $0 }), format: .number)
                if draft.settings.target == "page" {
                    TextField("Terrain ppi", value: Binding(get: { draft.settings.ppi ?? 0 }, set: { draft.settings.ppi = $0 }), format: .number)
                }
            }
            if draft.settings.target == "model" {
                Text("Portable GLB keeps all slopes inside the clip. Choose geometry only, relightable color or painted relief after saving. Cameras and labels stay in Studio.")
                    .font(.callout).foregroundStyle(.secondary)
                HStack {
                    TextField("Height factor", value: $draft.settings.heightFactor, format: .number)
                    Button("True scale · 1×") { draft.settings.heightFactor = 1 }
                    Button("Exaggerate · 2×") { draft.settings.heightFactor = 2 }
                }.buttonStyle(.bordered)
            } else {
                TextField("Height factor", value: $draft.settings.heightFactor, format: .number)
            }
            TextField("Pivot elevation (m)", value: $draft.settings.pivotM, format: .number)
            Toggle("Final quality", isOn: $draft.settings.finalQuality)
            DisclosureGroup("Crop and resource limits") {
                if draft.settings.target == "model" {
                    HStack {
                        Button("Halve width and height") { draft.halveClip() }
                        Button("Full scene") { draft.settings.clip = draft.catalog.clip }
                    }.buttonStyle(.bordered)
                    Text("Portable GLB keeps up to 512,000 native samples. Halving the clip keeps its centre fixed.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                TextField("West (m)", value: $draft.settings.clip.minX, format: .number)
                TextField("South (m)", value: $draft.settings.clip.minY, format: .number)
                TextField("East (m)", value: $draft.settings.clip.maxX, format: .number)
                TextField("North (m)", value: $draft.settings.clip.maxY, format: .number)
                TextField("Maximum bytes", value: $draft.settings.byteLimit, format: .number)
                TextField("Maximum triangles", value: $draft.settings.triangleLimit, format: .number)
            }
            Section("Layer transfer") {
                if draft.settings.target == "model" {
                    Text("Geometry only needs all other layers omitted. With materials, you can add visible water and ground routes. Water draws the terrain twice and counts toward the triangle limit.")
                        .font(.callout).foregroundStyle(.secondary)
                }
                if draft.layersChanged {
                    Text("The scene layers changed. Remove missing layers and review new layers, which start omitted.")
                    Button("Update Layer List") { draft.reconcileLayers() }
                }
                ForEach($draft.settings.layers, id: \.layerId) { $rule in
                    let layer = draft.catalog.layers.first { $0.layerId == rule.layerId }
                    HStack {
                        Picker(layer?.name ?? "Unavailable layer", selection: $rule.mode) {
                            if draft.settings.target == "model", let layer {
                                ForEach(layer.modelChoices, id: \.mode) { choice in
                                    Text(choice.label).tag(choice.mode)
                                }
                                if !layer.modelChoices.contains(where: { $0.mode == rule.mode }) {
                                    Text("Review · \(rule.mode)").tag(rule.mode).disabled(true)
                                }
                            } else {
                                Text("Preserve").tag("preserve")
                                Text("Bake").tag("bake")
                                Text("Approximate").tag("approximate")
                                Text("Sidecar").tag("sidecar")
                                Text("Omit").tag("omit")
                            }
                        }
                        Toggle("Required", isOn: $rule.required).disabled(layer?.role == "Terrain")
                    }
                }
            }
            Button("Reset Destination Settings") { draft.reset(draft.settings.target) }
            if let selected = draft.selected {
                Section("Copy saved settings") {
                    TextField("Copy name", text: $draft.copyName)
                    Button("Duplicate Saved Profile") {
                        commit(.duplicate(profileId: selected.profileId, name: draft.copyName), draft)
                    }
                }
            }
        }.formStyle(.grouped).disabled(model.preventsEdits)
        HStack {
            if let selected = draft.selected {
                Button("Delete…", role: .destructive) { deleting = true }
                    .confirmationDialog("Delete “\(selected.name)” from this scene?", isPresented: $deleting) {
                        Button("Delete Profile", role: .destructive) { commit(.delete(profileId: selected.profileId), draft) }
                    }
            }
            Spacer()
            Button(draft.selected == nil ? "Create Profile" : "Save Reviewed Settings") {
                if let current = draft.selected {
                    commit(.update(profileId: current.profileId, name: draft.name, settings: draft.settings), draft)
                } else {
                    commit(.create(name: draft.name, settings: draft.settings), draft)
                }
            }.disabled(draft.name.isEmpty || (draft.needsView && draft.settings.viewId == nil))
        }.disabled(model.preventsEdits)
    }

    private func reload(_ id: String? = nil) {
        error = nil
        let engine = model.document.engine
        let owner = engine.documentLifecycleControl()
        let sceneID = scene.sceneId
        let ticket = UUID()
        loadID = ticket
        draft = nil
        Task { @MainActor in
            defer { if loadID == ticket { loadID = nil } }
            do {
                let (catalog, views) = try await Task.detached(priority: .userInitiated) {
                    (try engine.sceneProfiles(sceneId: sceneID), try engine.sceneViews(sceneId: sceneID))
                }.value
                guard loadID == ticket, model.selection == sceneID else { return }
                guard !owner.isClosed(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId(),
                      catalog.revision == views.revision, engine.revision() == catalog.revision else {
                    throw EngineError.Failed(message: "The document changed. Reload the profile list.")
                }
                draft = StudioProfileDraft(catalog: catalog, views: views.views, owner: owner, id: id)
            } catch {
                guard loadID == ticket else { return }
                self.error = TerrainEditorError.message(error)
            }
        }
    }

    private func commit(_ edit: SceneProfileEdit, _ current: StudioProfileDraft) {
        guard model.active, draft === current, model.selection == current.catalog.sceneId else { return }
        var id: String?
        error = nil
        let changed = model.document.performScopedEngineEdit("Edit Scene Publishing Profile",
            expectedHistory: current.owner, onError: { error = TerrainEditorError.message($0) }) { engine, _ in
            guard !model.preventsEdits, !current.owner.isClosed(),
                  current.owner.incarnationId() == engine.documentLifecycleControl().incarnationId() else {
                throw EngineError.Failed(message: "The document is locked or has been replaced.")
            }
            id = try engine.editSceneProfile(sceneId: current.catalog.sceneId, edit: edit, expectedRevision: current.catalog.revision)
            return engine.revision() != current.catalog.revision
        }
        if changed {
            model.refresh()
            reload(id)
        } else if error == nil {
            error = "The settings are already up to date."
        }
    }
}
