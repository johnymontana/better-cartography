// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

@MainActor
struct StudioSceneLinks: View {
    let model: StudioSceneModel
    let scene: TerrainSceneSummary
    @State private var draft: SceneLinkDraft?
    @State private var error: String?

    var body: some View {
        Menu("Manage Scene") {
            Button("Duplicate Scene…") { begin(.duplicate) }.disabled(!scene.sourceCurrent)
            Button("Change Terrain…") { begin(.rebind) }
            Divider()
            Button("Delete Saved View…") { begin(.removeView) }
            Button("Delete Scene…") { begin(.delete) }
        }
        .fixedSize()
        .disabled(model.preventsEdits)
        .alert("Couldn’t review scene", isPresented: Binding(
            get: { error != nil }, set: { if !$0 { error = nil } }
        )) { Button("Reload") { model.refresh() } } message: { Text(error ?? "") }
        .sheet(item: $draft) { current in
            SceneLinkSheet(draft: current, cancel: { draft = nil }, submit: { commit(current) },
                           unlock: { commit(current, unlock: $0) })
        }
    }

    private func begin(_ action: SceneLinkDraft.Action) {
        guard model.active, draft == nil else { return }
        do {
            let engine = model.document.engine
            let owner = engine.documentLifecycleControl()
            let links = try engine.sceneReferences(sceneId: scene.sceneId)
            let views = try engine.sceneViews(sceneId: scene.sceneId)
            guard links.revision == views.revision, links.revision == model.catalog?.revision,
                  !owner.isClosed(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId() else {
                throw EngineError.Failed(message: "The document changed. Review the scene again.")
            }
            draft = SceneLinkDraft(action, owner: owner, links: links, views: views.views)
        } catch {
            self.error = TerrainEditorError.message(error)
        }
    }

    private func commit(_ current: SceneLinkDraft, unlock viewID: String? = nil) {
        guard model.active, draft === current else { return }
        var resultID: String?
        let changed = model.document.performScopedEngineEdit(
            viewID == nil ? current.action.rawValue : "Unlock 3D View", expectedHistory: current.owner,
            onError: { current.error = TerrainEditorError.message($0) }
        ) { engine, _ in
            guard !model.preventsEdits, !current.owner.isClosed(),
                  current.owner.incarnationId() == engine.documentLifecycleControl().incarnationId() else {
                throw EngineError.Failed(message: "This document is locked or has changed. Review the scene again.")
            }
            // Recovery must work even when the source cannot render a preview.
            if let viewID {
                guard current.views.contains(where: { $0.viewId == viewID && $0.locked }) else { return false }
                resultID = current.links.sceneId
                return try engine.editSceneView(sceneId: current.links.sceneId,
                    edit: .lock(viewId: viewID, locked: false), expectedRevision: current.links.revision) != nil
            }
            guard let edit = current.edit else { return false }
            resultID = try engine.changeSceneLinks(sceneId: current.links.sceneId, edit: edit,
                expectedRevision: current.links.revision)
            return true
        }
        guard changed else { return }
        draft = nil
        model.selection = resultID
        model.refresh()
    }
}

@MainActor @Observable
final class SceneLinkDraft: Identifiable {
    enum Action: String {
        case duplicate = "Duplicate Scene"
        case rebind = "Change Terrain"
        case removeView = "Delete Saved View"
        case delete = "Delete Scene"
    }

    let action: Action
    let owner: DocumentLifecycleControl
    let links: SceneReferenceCatalog
    let views: [SavedViewSummary]
    var name: String
    var layerID = ""
    var viewID = "" {
        didSet {
            if viewID != oldValue { replacement = ""; error = nil }
        }
    }
    var replacement = ""
    var error: String?

    init(_ action: Action, owner: DocumentLifecycleControl, links: SceneReferenceCatalog, views: [SavedViewSummary]) {
        self.action = action
        self.owner = owner
        self.links = links
        self.views = views
        name = links.sceneName + " copy"
    }

    var selected: SavedViewSummary? { views.first { $0.viewId == viewID } }
    var needsReplacement: Bool { selected?.isDefault == true && views.count > 1 }
    var edit: SceneLinkAction? {
        switch action {
        case .duplicate:
            return name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : .duplicate(name: name)
        case .delete:
            return views.contains(where: { $0.locked }) ? nil : .delete
        case .rebind:
            guard links.replacements.contains(where: { $0.id == layerID }) else { return nil }
            return .rebind(layerId: layerID)
        case .removeView:
            guard let selected, !selected.locked else { return nil }
            if needsReplacement && !views.contains(where: { $0.viewId == replacement && $0.viewId != viewID }) {
                return nil
            }
            return .removeView(viewId: viewID, replacement: needsReplacement ? replacement : nil)
        }
    }
}

@MainActor
private struct SceneLinkSheet: View {
    @Bindable var draft: SceneLinkDraft
    let cancel: () -> Void
    let submit: () -> Void
    let unlock: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(draft.action.rawValue).font(.headline)
            Text("\(draft.links.sceneName) · \(draft.links.sceneId.prefix(8))")
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if draft.action == .removeView {
                        removeView
                    } else {
                        terrain
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }.frame(height: 226)
            if let error = draft.error {
                Text(error).foregroundStyle(.red)
            }
            HStack {
                Spacer()
                Button("Cancel", action: cancel).keyboardShortcut(.cancelAction)
                Button(draft.action.rawValue, action: submit)
                    .disabled(draft.edit == nil)
            }
        }.padding(22).frame(width: 486)
    }

    @ViewBuilder private var terrain: some View {
        let links = draft.links
        Text("Terrain · \(links.layerName ?? "Missing layer") · \(links.layerId.prefix(8))")
            .foregroundStyle(.secondary)
        switch draft.action {
        case .duplicate:
            TextField("New scene name", text: $draft.name)
            Text("The copy will share this terrain and have its own saved views.")
            viewList(destination: "Independent copy")
        case .delete:
            Text("\(links.sceneName) → Removed. The terrain layer stays in the map.")
            viewList(destination: "Removed")
            if draft.edit == nil { Text("Unlock all saved views before deleting this scene.").foregroundStyle(.orange) }
        case .rebind:
            if links.replacements.isEmpty {
                Text("Prepare an unlocked replacement that covers the crop in the same grid CRS and vertical reference.")
            } else {
                Picker("Replace with", selection: $draft.layerID) {
                    Text("Choose terrain…").tag("")
                    ForEach(links.replacements, id: \.id) { layer in
                        Text("\(layer.name) · \(layer.id.prefix(8))").tag(layer.id)
                    }
                }
                if let layer = links.replacements.first(where: { $0.id == draft.layerID }) {
                    let source = links.layerName ?? "Missing layer"
                    Text("\(links.sceneName) · \(source) → \(layer.name)" +
                         (layer.id == links.layerId ? " (new generation)" : ""))
                    Text("Cameras and crops stay in place. Check target heights against the new terrain, especially when vertical references are unverified.")
                }
            }
        case .removeView:
            EmptyView()
        }
        ForEach(links.users.filter { $0.id != links.sceneId }, id: \.id) { user in
            Text("\(user.name) · \(user.id.prefix(8)) → Keeps current terrain").font(.callout)
        }
        ForEach(links.frames, id: \.id) { frame in
            Label(frame.name, systemImage: "mountain.2").font(.callout)
        }
    }

    private func viewList(destination: String) -> some View {
        ForEach(draft.views, id: \.viewId) { view in
            Text("\(view.name)\(view.isDefault ? " · Default" : "")\(view.locked ? " · Locked" : "") → \(destination)")
                .font(.callout)
            if view.locked && draft.action == .delete {
                Button("Unlock “\(view.name)”") { unlock(view.viewId) }
            }
        }
    }

    @ViewBuilder private var removeView: some View {
        if draft.views.isEmpty {
            Text("This scene has no saved views.")
        } else {
            Picker("Saved view", selection: $draft.viewID) {
                Text("Choose view…").tag("")
                ForEach(draft.views, id: \.viewId) { view in Text(view.name).tag(view.viewId) }
            }
        }
        if let selected = draft.selected {
            if selected.locked {
                Text("Unlocking keeps this view and closes the review.").foregroundStyle(.secondary)
                Button("Unlock View") { unlock(selected.viewId) }
            } else {
                Text("\(selected.name) → Removed")
                if draft.needsReplacement {
                    Picker("Reset Camera", selection: $draft.replacement) {
                        Text("Choose replacement…").tag("")
                        ForEach(draft.views.filter { $0.viewId != selected.viewId }, id: \.viewId) { view in
                            Text(view.name).tag(view.viewId)
                        }
                    }
                }
                let destination = draft.views.first { $0.viewId == draft.replacement }?.name
                ForEach(selected.consumers, id: \.id) { consumer in
                    Text("\(consumer.label) · \(selected.name) → \(destination ?? (draft.needsReplacement ? "Choose view" : "Fit terrain"))")
                }
                if selected.consumers.isEmpty {
                    Text("No other links will change.").foregroundStyle(.secondary)
                }
            }
        }
    }
}
