// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Selection and recall only change this window. A confirmation retains the
/// exact consumer list, document incarnation, and pose shown when it opened.
@MainActor
struct StudioSavedViews: View {
    let document: MapDocument
    let sceneID: String
    let camera: SceneCamera
    var currentCrop: TerrainSceneExtent? = nil
    var showColors = true
    var readOnly = false
    let apply: (SceneCamera, TerrainSceneExtent?, Bool) -> Void

    @State private var selectedID = ""
    @State private var snapshot: SavedViewCatalog?
    @State private var owner: DocumentLifecycleControl?
    @State private var draft: StudioSavedViewDraft?
    @State private var loadError: String?

    private var selected: SavedViewSummary? {
        snapshot?.views.first { $0.viewId == selectedID }
    }

    var body: some View {
        GroupBox("Saved views") {
            VStack(alignment: .leading, spacing: 8) {
                if let loadError {
                    Text(loadError).foregroundStyle(.red)
                    Button("Reload") { refresh() }
                } else if let snapshot, snapshot.sceneId == sceneID {
                    if let selected {
                        Picker("View", selection: $selectedID) {
                            ForEach(snapshot.views, id: \.viewId) { view in
                                Text(view.name + (view.locked ? " · Locked" : "") +
                                     (view.isDefault ? " · Default" : "")).tag(view.viewId)
                            }
                        }
                        Text(viewDescription(selected.pose))
                            .font(.callout).monospacedDigit().foregroundStyle(.secondary)
                        HStack {
                            Button("Recall") { recall(selected) }
                            Button("Update…") { begin(.update) }
                                .disabled(selected.locked || readOnly || document.isLocked)
                            Menu("Manage") {
                                Button("Rename…") { begin(.rename) }.disabled(selected.locked)
                                Button("Duplicate…") { begin(.duplicate) }
                                Button("Use for Reset Camera…") { begin(.makeDefault) }
                                    .disabled(selected.isDefault)
                                Button("Restore Original View…") { begin(.reset) }
                                    .disabled(selected.locked || !selected.canReset)
                                Divider()
                                Button(selected.locked ? "Unlock View…" : "Lock View…") { begin(.lock) }
                            }.disabled(readOnly || document.isLocked).fixedSize()
                        }
                    } else {
                        Text("The first saved view becomes the destination for Reset Camera.")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                    Button(snapshot.views.isEmpty ? "Save View…" : "Save As New View…") { begin(.save) }
                        .disabled(readOnly || document.isLocked)
                }
            }.frame(maxWidth: .infinity, alignment: .leading).padding(6)
        }
        .onAppear { refresh() }
        .onChange(of: sceneID) { draft = nil; selectedID = ""; refresh() }
        .onChange(of: document.state.refreshGeneration) { refresh() }
        .sheet(item: $draft) { current in
            SavedViewSheet(draft: current, cancel: { draft = nil }, submit: { submit(current) })
        }
    }

    private func refresh() {
        do {
            let control = document.engine.documentLifecycleControl()
            let catalog = try document.engine.sceneViews(sceneId: sceneID)
            guard !control.isClosed(), control.incarnationId() == document.engine.documentLifecycleControl().incarnationId() else {
                throw EngineError.Failed(message: "The document changed. Reload the saved views.")
            }
            snapshot = catalog
            owner = control
            loadError = nil
            if selected == nil {
                selectedID = catalog.views.first(where: { $0.isDefault })?.viewId ?? ""
            }
        } catch {
            loadError = TerrainEditorError.message(error)
            snapshot = nil
            owner = nil
        }
    }

    private func begin(_ action: StudioSavedViewDraft.Action) {
        guard let owner, let snapshot, snapshot.sceneId == sceneID, draft == nil else { return }
        draft = StudioSavedViewDraft(owner: owner, catalog: snapshot, selected: selected, action: action,
            live: SavedViewPose(camera: camera, crop: currentCrop, showColors: showColors))
    }

    private func recall(_ view: SavedViewSummary) {
        guard let owner, !owner.isClosed(), owner.incarnationId() == document.engine.documentLifecycleControl().incarnationId(),
              snapshot?.sceneId == sceneID, snapshot?.revision == document.engine.revision() else {
            refresh()
            return
        }
        apply(view.pose.camera, view.pose.crop, view.pose.showColors)
    }

    private func submit(_ current: StudioSavedViewDraft) {
        guard draft === current, current.catalog.sceneId == sceneID else { return }
        guard let affected = current.commit(in: document) else { return }
        draft = nil
        selectedID = affected
        refresh()
        if let selected, [.save, .update, .reset, .duplicate].contains(current.action) {
            recall(selected)
        }
    }
}

private func viewDescription(_ pose: SavedViewPose) -> String {
    let c = pose.camera
    let color = pose.showColors ? "Color" : "Height"
    return "\(c.headingDeg.formatted())° heading · \(c.depressionDeg.formatted())° depression · \(c.widthM.formatted()) m wide · \(c.exaggeration.formatted())× · \(color)"
}

@MainActor @Observable
final class StudioSavedViewDraft: Identifiable {
    enum Action: Equatable {
        case save, update, duplicate, rename, reset, lock, makeDefault
    }

    let owner: DocumentLifecycleControl
    let catalog: SavedViewCatalog
    let selected: SavedViewSummary?
    let action: Action
    let camera: SceneCamera
    var showColors: Bool
    var name: String
    var crop = StudioSceneInput()
    var error: String?

    var needsName: Bool { [.save, .duplicate, .rename].contains(action) }
    var usesLivePose: Bool { action == .save || action == .update }
    var title: String {
        switch action {
        case .save: "Save View"
        case .rename: "Rename View"
        case .update: "Update View"
        case .duplicate: "Duplicate View"
        case .reset: "Restore Original View"
        case .lock: selected?.locked == true ? "Unlock View" : "Lock View"
        case .makeDefault: "Use for Reset Camera"
        }
    }

    init(owner: DocumentLifecycleControl, catalog: SavedViewCatalog, selected: SavedViewSummary?,
         action: Action, live: SavedViewPose) {
        self.owner = owner
        self.catalog = catalog
        self.selected = selected
        self.action = action
        self.camera = live.camera
        self.showColors = live.showColors
        name = action == .rename ? selected?.name ?? "" : ""
        if let extent = live.crop {
            crop.minX = String(extent.minX)
            crop.minY = String(extent.minY)
            crop.maxX = String(extent.maxX)
            crop.maxY = String(extent.maxY)
        }
    }

    private func edit() throws -> SavedViewEdit {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let id = selected?.viewId ?? ""
        if action != .save && id.isEmpty { throw EngineError.Failed(message: "Select a saved view.") }
        switch action {
        case .save, .update:
            let pose = SavedViewPose(camera: camera, crop: try crop.crop(in: catalog.sceneCrop), showColors: showColors)
            return action == .save ? .save(name: trimmed, pose: pose) : .update(viewId: id, pose: pose)
        case .duplicate: return .duplicate(viewId: id, name: trimmed)
        case .rename: return .rename(viewId: id, name: trimmed)
        case .reset: return .reset(viewId: id)
        case .lock: return .lock(viewId: id, locked: selected?.locked != true)
        case .makeDefault: return .makeDefault(viewId: id)
        }
    }

    func commit(in document: MapDocument) -> String? {
        error = nil
        var id: String?
        let changed = document.performScopedEngineEdit(title, expectedHistory: owner,
            onError: { self.error = TerrainEditorError.message($0) }) { engine, _ in
            guard !document.isLocked else { throw EngineError.Failed(message: "Unlock this document first.") }
            guard self.owner.incarnationId() == engine.documentLifecycleControl().incarnationId() else {
                throw EngineError.Failed(message: "The document was replaced. Reopen Saved Views.")
            }
            id = try engine.editSceneView(sceneId: catalog.sceneId, edit: edit(), expectedRevision: catalog.revision)
            return id != nil
        }
        if !changed && error == nil { error = "The saved view is already up to date." }
        return changed ? id : nil
    }
}

@MainActor
private struct SavedViewSheet: View {
    @Bindable var draft: StudioSavedViewDraft
    let cancel: () -> Void
    let submit: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(draft.title).font(.headline)
            if draft.action != .save, let view = draft.selected {
                Text(view.name).font(.title3)
                if draft.action == .update || draft.action == .reset {
                    Text("Currently saved").font(.caption)
                    Text(viewDescription(view.pose))
                    Text(view.consumers.isEmpty ? "No dependent items." : "Also updates")
                    ForEach(view.consumers, id: \.id) { consumer in
                        Label(consumer.label, systemImage: "link")
                    }
                    if draft.action == .reset {
                        Text("Restore the camera, crop and color visibility from when this view was first saved.")
                    }
                }
            }
            if draft.needsName { TextField("View name", text: $draft.name) }
            if draft.usesLivePose {
                let extent = draft.catalog.sceneCrop
                Text("Current camera").font(.caption)
                Text(viewDescription(SavedViewPose(camera: draft.camera, crop: nil, showColors: draft.showColors)))
                Toggle("Show surface colors", isOn: $draft.showColors)
                DisclosureGroup(draft.crop.customized ? "Custom crop" : "Crop to scene bounds") {
                    VStack(alignment: .leading) {
                        Text("Grid metres. Leave a field blank to use the scene edge.").font(.caption)
                        HStack {
                            field("Minimum easting", $draft.crop.minX, extent.minX)
                            field("Maximum easting", $draft.crop.maxX, extent.maxX)
                        }
                        HStack {
                            field("Minimum northing", $draft.crop.minY, extent.minY)
                            field("Maximum northing", $draft.crop.maxY, extent.maxY)
                        }
                        Button("Use Full Scene") { draft.crop = StudioSceneInput() }
                    }
                }
                if draft.catalog.views.isEmpty {
                    Text("Saving a view requires an app that reads project version 33.").font(.callout)
                }
            }
            if let error = draft.error {
                TerrainDiagnosticsView(messages: [error], maximumHeight: 62).foregroundStyle(.red)
            }
            HStack {
                Spacer()
                Button("Cancel", action: cancel).keyboardShortcut(.cancelAction)
                Button(draft.title, action: submit)
                    .disabled(draft.needsName && draft.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .keyboardShortcut(.defaultAction)
            }
        }.padding(18).frame(width: 440)
    }

    private func field(_ title: String, _ value: Binding<String>, _ placeholder: Double) -> some View {
        VStack(alignment: .leading) {
            Text(title).font(.caption)
            TextField(title, text: value, prompt: Text(String(placeholder)))
        }
    }
}
