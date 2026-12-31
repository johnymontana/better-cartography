// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Suggested for This Map. Browsing and editing the source list only
/// inspect the map. The reviewed group is the single path to Add.
@MainActor
struct CatalogRecipeCard: View {
    @Bindable var model: CatalogRecipeModel
    let summary: CatalogRecipeSummary
    @State private var copiedCheck: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label("Basemap", systemImage: "square.stack.3d.up.fill").font(.headline)
            Picker("Preset", selection: Binding(get: { summary.recipeId }, set: model.select)) {
                ForEach(model.recipes) { recipe in
                    Text(recipe.title).tag(recipe.recipeId)
                }
            }
            Text(summary.summary).font(.caption).foregroundStyle(.secondary)
            if let scale = summary.scaleDenominator {
                Text("Output 1:\(scale.formatted()) · \(summary.roles.count) roles").font(.caption.weight(.medium))
            }
            if let total = model.totalDownload {
                Text("Download \(total)").font(.caption).foregroundStyle(.secondary)
            }
            if let reason = summary.fitsReason ?? model.error ?? model.addDisabledReason {
                Text(reason).font(.caption).foregroundStyle(.orange)
            }
            Button("Customize sources…") { model.edit(); model.customizing = true }
                .accessibilityLabel("Customize sources")
            if let reason = model.jobFailure { Text(reason).font(.caption).foregroundStyle(.orange) }
            if let plan = model.plan {
                Text(plan.roles.map(\.title).joined(separator: " · "))
                    .font(.caption).foregroundStyle(.secondary)
                if !plan.missingRoles.isEmpty {
                    Label("\(plan.missingRoles.count) unavailable roles", systemImage: "exclamationmark.triangle")
                        .font(.caption)
                }
                let prior = plan.roles.filter { !model.inventory.matching($0.datasetId).isEmpty }.count
                if prior > 0 {
                    Text("\(prior) sources already appear in this map").font(.caption.weight(.medium))
                }
            }
            Button("Review Basemap…") { model.review(); model.reviewing = true }
                .disabled(model.plan == nil || model.isPlanning)
                .help("Inspect roles, existing coverage and transfers before adding")
            if let plan = model.activePlan {
                CatalogJobCard(model: model.document.catalogJobs, stages: plan.stages,
                               operations: [NetworkJobPresentation.recipeOperationID])
            }
            if let check = model.assistantCheck {
                Button {
                    let clipboard = NSPasteboard.general
                    clipboard.clearContents()
                    copiedCheck = clipboard.setString(check.prompt, forType: .string) ? check.prompt : nil
                } label: {
                    Label(copiedCheck == check.prompt ? "Copied · Paste in Assistant" : "Copy check for Assistant",
                          systemImage: "doc.on.doc")
                }
                .help("Copy a request to check this job’s layers, gaps and offline readiness. Paste it in Assistant to run it.")
            }
            if let outcome = model.delivered, let group = outcome.groupId {
                Label(outcome.partial ? "Partial group · Check layers and coverage" : outcome.groupName,
                      systemImage: outcome.partial ? "exclamationmark.triangle" : "square.stack.3d.up")
                    .font(.callout.weight(.medium))
                DisclosureGroup("Prepare Offline") {
                    ForEach(outcome.roles, id: \.role) { role in
                        if role.status == "added", let layer = role.layerId,
                           model.document.state.layers.contains(where: { $0.id == layer && $0.parentId == group }) {
                            Text(role.role.capitalized).font(.caption.weight(.medium))
                            if case .partial(let missing) = role.snapshot?.completeness {
                                Text("Partial coverage · \(missing)").font(.caption).foregroundStyle(.orange)
                            }
                            CatalogRecipeOfflineSection(document: model.document, layerID: layer, role: role)
                        } else if role.status != "omitted" {
                            Text("\(role.role.capitalized) · Check layer").foregroundStyle(.orange)
                        }
                    }
                }
            }
        }
        .padding(.vertical, 4)
        .onAppear { model.document.catalogJobs.attach() }
        .sheet(isPresented: $model.customizing) {
            CatalogRecipeReview(model: model, summary: summary)
        }
    }
}

/// A grouped layer can be refreshed without changing its ID. Re-read its
/// source before offering the same offline actions as the Data inspector.
@MainActor
struct CatalogRecipeOfflineSection: View {
    let document: MapDocument
    let layerID: String
    let role: CatalogRecipeRoleOutcome
    @State private var loaded: Request?
    @State private var report: CatalogLayerSourceReport?

    struct Request: Equatable, Sendable {
        let layerID: String
        let generation: Int

        @MainActor
        func section(in document: MapDocument, role: CatalogRecipeRoleOutcome,
                     report: CatalogLayerSourceReport?) -> LayerOfflineSection? {
            guard generation == document.state.refreshGeneration, role.status == "added",
                  role.layerId == layerID, let report, report.layerId == layerID,
                  role.snapshot == report.snapshot else { return nil }
            let snapshot = report.snapshot
            return LayerOfflineSection(document: document, layerID: layerID,
                                       hasSubset: snapshot.overture != nil,
                                       locations: snapshot.resolvedAssets.map(\.location), credential: snapshot.credential)
        }
    }

    private var request: Request {
        Request(layerID: layerID, generation: document.state.refreshGeneration)
    }

    var body: some View {
        VStack(alignment: .leading) {
            if loaded != request {
                Text("Checking source…").font(.caption)
            } else if let section = request.section(in: document, role: role, report: report) {
                section
            } else {
                Text("Couldn’t verify this source. Inspect the layer in Data.").font(.caption)
            }
        }
        .task(id: request) {
            let expected = request
            let engine = document.engine
            let result = await Task.detached(priority: .utility) { () -> CatalogLayerSourceReport? in
                guard let json = try? engine.layerSource(layerId: expected.layerID) else { return nil }
                return try? CatalogJSON.decode(CatalogLayerSourceReport.self, from: json)
            }.value
            guard !Task.isCancelled, request == expected else { return }
            report = result
            loaded = expected
        }
    }
}

@MainActor
private struct CatalogRecipeReview: View {
    @Bindable var model: CatalogRecipeModel
    let summary: CatalogRecipeSummary
    private var reviewing: Bool { model.reviewedID != nil && model.reviewedID == model.plan?.recipePlanId }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label(reviewing ? "Review group" : "Customize sources", systemImage: "square.stack.3d.up")
                .font(.title2.weight(.semibold))
            HStack {
                Text(summary.groupName).font(.headline)
                if let scale = summary.scaleDenominator { Text("1:\(scale.formatted())") }
                Spacer()
                Text("Drawing order · Bottom first").foregroundStyle(.secondary)
            }
            Text("Each layer stays editable in the group. Automatic moves a matching offline layer into the group or plans a download. Undo restores the previous order.")
                .font(.callout).foregroundStyle(.secondary)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(summary.roles, id: \.role) { role in
                        source(role)
                        Divider()
                    }
                }
            }
            if let total = model.totalDownload { Text("Expected download · \(total)").font(.callout.bold()) }
            if !reviewing {
                Toggle("Keep completed layers if a download fails", isOn: $model.keepCompleted)
            } else if model.keepCompleted {
                Text("A failed download or a gap in coverage can leave a partial group.").foregroundStyle(.orange)
            }
            if reviewing, let plan = model.plan, plan.acquirable, model.downloadsRegionalOSM {
                Toggle("Download the whole Liechtenstein file when I choose Add to Map", isOn: Binding(
                    get: { model.confirmedOSMPlan == plan.recipePlanId },
                    set: { model.confirmedOSMPlan = $0 ? plan.recipePlanId : nil }
                ))
            }
            if let reason = model.addError ?? model.addDisabledReason {
                Text(reason).font(.callout).foregroundStyle(.orange)
            }
            HStack {
                Button("Cancel") { model.customizing = false }.keyboardShortcut(.cancelAction)
                Spacer()
                if model.isPlanning { ProgressView().controlSize(.small) }
                if reviewing {
                    Button("Back") { model.edit() }
                    Button("Add to Map") {
                        if model.add() != nil { model.customizing = false }
                    }
                    .disabled(!model.canAdd)
                } else {
                    Button("Review group") { model.review() }
                        .disabled(model.isPlanning || model.plan == nil)
                }
            }
        }
        .padding(22)
        .frame(width: 620, height: 630)
    }

    @ViewBuilder private func source(_ role: CatalogRecipeRole) -> some View {
        let planned = model.plan?.roles.first { $0.role == role.role }
        HStack {
            Text(role.title).font(.body.weight(.medium))
            Text(role.required ? "Required" : "Optional").font(.caption).foregroundStyle(.secondary)
            Spacer()
            if !reviewing {
                Picker(role.title, selection: Binding(get: { model.choice(for: role.role) },
                                                      set: { model.choose($0, for: role.role) })) {
                    Text("Automatic").tag(nil as CatalogRecipeChoice?)
                    if let id = planned?.local?.layerId ?? model.choice(for: role.role)?.layerId {
                        Text("Use saved layer").tag(CatalogRecipeChoice(kind: "existing", layerId: id))
                    }
                    ForEach([role.datasetId] + (role.alternatives ?? []), id: \.self) { id in
                        Text(sourceTitle(id)).tag(CatalogRecipeChoice(kind: "download", datasetId: id))
                    }
                    Text("Remove source").tag(CatalogRecipeChoice(kind: "omit"))
                }
                .labelsHidden().frame(maxWidth: 310)
            }
        }
        if let planned {
            let line = CatalogRecipeModel.line(planned)
            VStack(alignment: .leading, spacing: 3) {
                Text("\(line.dataset) · \(line.licence) · \(line.download)")
                if let plan = planned.plan {
                    Text("\(plan.destination.destinationHost) · \(plan.destination.sends)")
                    if let notice = plan.rights?.notice { Text(notice) }
                }
                if let local = planned.local {
                    Text("Move saved layer \(local.layerId) into \(summary.groupName).")
                }
                if let credit = planned.plan?.attribution ?? planned.local?.credit { Text(credit) }
                if let missing = planned.missing { Text(missing).foregroundStyle(.orange) }
            }
            .font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
        }
    }

    private func sourceTitle(_ id: String) -> String {
        if id.contains("admin_0_countries") { return "Countries · Natural Earth de facto" }
        if id == "usgs.3dep-1m" { return "USGS 1 m · Requires survey review" }
        return "Acquire \(id)"
    }
}
