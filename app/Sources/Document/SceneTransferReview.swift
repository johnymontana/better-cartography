// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Confirmation is scoped to this live profile and dismissed with the
/// inspector. Writers independently verify the current dependencies.
@MainActor
struct SceneTransferReview: View {
    let model: StudioSceneModel
    let scene: TerrainSceneSummary
    let profile: PublishedSceneProfile
    @Binding var approval: SceneTransferApproval?
    var material: SceneGlbMaterial?
    var kit: SceneKitOptions?
    @State private var showing = false

    var body: some View {
        HStack {
            Button("Review transfer…") {
                approval = nil
                showing = true
            }.disabled(profile.stale)
            if approval != nil {
                Label("Reviewed for these inputs", systemImage: "checkmark.circle")
            }
        }
        .sheet(isPresented: $showing) {
            if let revision = model.catalog?.revision {
                TransferSheet(engine: model.document.engine, sceneID: scene.sceneId, gridCrs: scene.gridCrs,
                              profile: profile, revision: revision, material: material, kit: kit, approval: $approval)
                    .id(profile.profileId)
            }
        }
        .onChange(of: profile.profileId) { reset() }
        .onChange(of: profile.fingerprint) { reset() }
        .onChange(of: material) { reset() }
        .onChange(of: kit) { reset() }
        .onChange(of: model.catalog?.revision) { reset() }
        .onDisappear { reset() }
    }

    private func reset() {
        approval = nil
        showing = false
    }
}

@MainActor
private struct TransferSheet: View {
    let engine: Engine
    let sceneID: String
    let gridCrs: String
    let profile: PublishedSceneProfile
    let revision: UInt64
    let material: SceneGlbMaterial?
    let kit: SceneKitOptions?
    @Binding var approval: SceneTransferApproval?
    @Environment(\.dismiss) private var dismiss
    @State private var plan: SceneTransferPlan?
    @State private var draft = SceneTransferApproval(fingerprint: "", layers: [])
    @State private var checking = false
    @State private var error: String?
    @State private var owner: DocumentLifecycleControl?
    @State private var task: Task<Void, Never>?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Review transfer").font(.title2.bold())
            Text(profile.name).font(.headline)
            if let plan {
                if let kit {
                    Text("Artist Kit · \(profile.settings.heightFactor.formatted())× height · \(kit.includedExtras)")
                        .fixedSize(horizontal: false, vertical: true)
                    let clip = profile.settings.clip
                    Text("\(gridCrs) · E \(clip.minX.formatted()) to \(clip.maxX.formatted()) m · N \(clip.minY.formatted()) to \(clip.maxY.formatted()) m")
                        .font(.callout).monospacedDigit().textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                    Label(kit.locationDisclosure, systemImage: kit.geographic ? "location.fill" : "location.slash")
                        .fixedSize(horizontal: false, vertical: true)
                } else if profile.settings.target == "model" {
                    Text("\(material?.title ?? "Geometry only") · All slopes inside the clip at \(profile.settings.heightFactor.formatted())× height. Review rights, losses and omissions. Share credits.json with the model and keep receipt.json private.")
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    Text("Only reviewed terrain samples, colors and water coverage can leave this project. Public credits travel with the output.")
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        ForEach(plan.elements.indices, id: \.self) { index in
                            TransferLayerRow(item: plan.elements[index], draft: $draft.layers[index])
                        }
                        Text("Always excluded").font(.headline)
                        ForEach(plan.excluded, id: \.self) { Text($0) }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }.disabled(checking)
            } else if error == nil {
                ProgressView("Checking dependencies…")
            }
            if let error {
                Label(error, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
            HStack {
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                Button("Confirm review") { check() }
                    .disabled(checking || plan?.elements.allSatisfy { $0.blocker == nil } != true)
            }
        }
        .padding(20).frame(width: 534, height: 548)
        .task { await load() }
        .onDisappear { task?.cancel() }
    }

    private func current(_ owner: DocumentLifecycleControl) -> Bool {
        !owner.isClosed() && owner.incarnationId() == engine.documentLifecycleControl().incarnationId()
            && engine.revision() == revision
    }

    private func load() async {
        let live = engine.documentLifecycleControl()
        owner = live
        let id = profile.profileId
        do {
            let result = try await Task.detached(priority: .userInitiated) { [engine, sceneID, revision, material, kit] in
                if let kit {
                    _ = try engine.validateSceneKit(sceneId: sceneID, profileId: id, expectedRevision: revision,
                                                    options: kit)
                    return try engine.sceneKitPlan(sceneId: sceneID, profileId: id, expectedRevision: revision,
                                                   options: kit)
                }
                if let material {
                    return try engine.sceneMaterialPlan(sceneId: sceneID, profileId: id,
                                                        expectedRevision: revision, material: material)
                }
                return try engine.sceneTransferPlan(sceneId: sceneID, profileId: id, expectedRevision: revision)
            }.value
            guard !Task.isCancelled else { return }
            guard current(live) else {
                error = "Inputs changed. Close this sheet and reload the profile."
                return
            }
            draft = result.template
            plan = result
        } catch {
            self.error = tableErrorMessage(error)
        }
    }

    private func check() {
        guard let owner, current(owner) else {
            error = "Reload the profile and review its current inputs."
            return
        }
        checking = true
        let candidate = draft
        let id = profile.profileId
        task = Task {
            defer { checking = false }
            do {
                _ = try await Task.detached(priority: .userInitiated) { [engine, sceneID, revision, material, kit] in
                    if let kit {
                        return try engine.checkSceneKitTransfer(sceneId: sceneID, profileId: id,
                            expectedRevision: revision, options: kit, approval: candidate)
                    }
                    if let material {
                        return try engine.checkSceneMaterialTransfer(sceneId: sceneID, profileId: id,
                            expectedRevision: revision, material: material, approval: candidate)
                    }
                    return try engine.checkSceneTransfer(sceneId: sceneID, profileId: id,
                                                         expectedRevision: revision, approval: candidate)
                }.value
                guard !Task.isCancelled, current(owner) else {
                    error = "Reload the profile and review its current inputs."
                    return
                }
                approval = candidate
                dismiss()
            } catch {
                self.error = tableErrorMessage(error)
            }
        }
    }
}

private struct TransferLayerRow: View {
    let item: SceneTransferElement
    @Binding var draft: SceneLayerApproval

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 7) {
                Text(item.name).font(.headline)
                Text("\(item.role) · \(item.mode) · \(item.required ? "Required" : "Optional")")
                    .foregroundStyle(.secondary)
                Text(item.consequence)
                if let blocker = item.blocker {
                    Label(blocker, systemImage: "lock.fill").foregroundStyle(.orange)
                } else {
                    if item.mode != "Omit" {
                        if let credit = item.credit {
                            Text(credit).textSelection(.enabled)
                        } else {
                            TextField("Public credit for this layer", text: $draft.attribution)
                        }
                        Toggle("I have rights to process, print, embed and redistribute this content.",
                               isOn: $draft.rightsConfirmed)
                        Toggle("I checked the clip. No recognizable site needs redaction.",
                               isOn: $draft.siteReviewed)
                    }
                    Toggle("I accept this transfer and its losses.", isOn: $draft.lossesConfirmed)
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}
