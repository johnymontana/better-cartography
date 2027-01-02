// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

@MainActor
struct StudioFeatureRepair: View {
    let model: StudioSceneModel
    let scene: TerrainSceneSummary
    @State private var editing = false

    var body: some View {
        Button("Review Feature Links…", systemImage: "link") { editing = true }
            .disabled(!model.active)
            .sheet(isPresented: $editing) {
                RepairSheet(model: model, sceneID: scene.sceneId)
            }
    }
}

@MainActor
private struct RepairSheet: View {
    enum Action: String, CaseIterable {
        case refresh = "Check source"
        case replace = "Relink"
        case suppress = "Suppress"
    }
    let model: StudioSceneModel
    let sceneID: String
    @Environment(\.dismiss) private var dismiss
    @State private var owner: DocumentLifecycleControl?
    @State private var catalog: SceneFeatureCatalog?
    @State private var featureID = ""
    @State private var action = Action.refresh
    @State private var layer = ""
    @State private var column = ""
    @State private var key = ""
    @State private var error: String?
    @State private var reviewed: SceneRepairReview?
    @State private var checking = false
    @State private var ticket = UUID()

    private var request: SceneRepairRequest {
        let address = SceneFeatureAddress(layerId: layer, keyColumn: column, key: key)
        return SceneRepairRequest(featureId: featureID, replacement: action == .replace ? address : nil,
                                  suppress: action == .suppress)
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Review Feature Links").font(.headline)
            if let catalog, !catalog.features.isEmpty {
                Picker("Feature", selection: $featureID) {
                    ForEach(catalog.features, id: \.featureId) { binding in
                        Text("\(binding.keyColumn) = \(binding.key) · \(binding.layerId.prefix(8))\(binding.suppressed ? " · Suppressed" : "")")
                            .tag(binding.featureId)
                    }
                }
                Picker("Action", selection: $action) {
                    ForEach(Action.allCases, id: \.self) { option in Text(option.rawValue).tag(option) }
                }.pickerStyle(.segmented)
                if action == .replace {
                    Picker("New source", selection: $layer) {
                        Text("Select a layer…").tag("")
                        ForEach(catalog.candidates, id: \.layerId) { source in
                            Text("\(source.name) · \(source.layerId.prefix(8))").tag(source.layerId)
                        }
                    }
                    TextField("Persistent key column", text: $column)
                    TextField("Exact key value", text: $key)
                }
                HStack {
                    Button("Compare") { compare() }
                        .disabled(checking || featureID.isEmpty || (action == .replace && (layer.isEmpty || column.isEmpty || key.isEmpty)))
                    if checking { ProgressView().controlSize(.small) }
                }
                if let proposal = reviewed {
                    Divider()
                    Text(proposal.message).fixedSize(horizontal: false, vertical: true)
                    Group {
                        Text("Keep anchor at \(proposal.east.formatted()) E, \(proposal.north.formatted()) N")
                        if let x = proposal.candidateEast, let y = proposal.candidateNorth {
                            Text("Source location \(x.formatted()) E, \(y.formatted()) N")
                        }
                    }.monospacedDigit()
                    Text("Coordinates in terrain grid metres.").foregroundStyle(.secondary)
                    if !proposal.views.isEmpty {
                        Text("Shared by \(proposal.views.joined(separator: ", "))").lineLimit(3)
                    }
                }
            } else if catalog != nil {
                Text("Add a feature in Scene Layers before reviewing links.")
            }
            if let error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                Button("Reload") { reload() }
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button(action == .suppress ? "Suppress" : "Accept Link") { accept() }
                    .disabled(model.document.isLocked || checking || reviewed?.canApply != true)
            }
        }
        .padding(22).frame(width: 510)
        .onAppear { reload() }
        .onDisappear { invalidate() }
        .onChange(of: request) { invalidate() }
        .onChange(of: model.catalog?.revision) {
            invalidate()
            error = "The document changed. Reload the links before continuing."
        }
    }
    private func invalidate() {
        ticket = UUID()
        reviewed = nil
        checking = false
        error = nil
    }
    private func reload() {
        invalidate()
        let engine = model.document.engine
        owner = engine.documentLifecycleControl()
        do {
            let fresh = try engine.sceneFeatures(sceneId: sceneID)
            catalog = fresh
            if !fresh.features.contains(where: { $0.featureId == featureID }) {
                featureID = fresh.features.first?.featureId ?? ""
            }
        } catch {
            catalog = nil
            self.error = TerrainEditorError.message(error)
        }
    }
    private func compare() {
        invalidate()
        let token = ticket, choice = request, id = sceneID, engine = model.document.engine
        checking = true
        Task {
            defer { if token == ticket { checking = false } }
            do {
                let proposal = try await Task.detached(priority: .userInitiated) {
                    try engine.reviewSceneRepair(sceneId: id, request: choice)
                }.value
                guard ticket == token else { return }
                guard owner?.incarnationId() == model.document.engine.documentLifecycleControl().incarnationId(),
                      proposal.revision == catalog?.revision else {
                    error = "The document changed. Reload the links."
                    return
                }
                reviewed = proposal
            } catch {
                if token == ticket { self.error = TerrainEditorError.message(error) }
            }
        }
    }
    private func accept() {
        guard let owner, let review = reviewed, review.canApply, model.active, model.selection == sceneID else { return }
        let choice = request
        let result = model.document.performScopedEngineEdit("Repair Scene Feature", expectedHistory: owner,
            onError: { self.error = TerrainEditorError.message($0) }) { engine, _ in
                guard !model.document.isLocked, !owner.isClosed(),
                      owner.incarnationId() == engine.documentLifecycleControl().incarnationId() else {
                    throw EngineError.Failed(message: "The document was replaced or locked.")
                }
                return try engine.applySceneRepair(sceneId: sceneID, request: choice, signature: review.signature,
                                                   expectedRevision: review.revision)
            }
        if result { dismiss(); model.refresh() }
    }
}
