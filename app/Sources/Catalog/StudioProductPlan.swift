// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Source receipts live in this document only. Never infer coverage from
/// layer names, display styles, or a missing receipt.
@MainActor @Observable
final class StudioProductInventory {
    private(set) var reports: [CatalogLayerSourceReport] = []
    private(set) var unavailable = 0
    private(set) var loading = false
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var task: Task<Void, Never>?

    func refresh(_ document: MapDocument) {
        task?.cancel()
        generation &+= 1
        let stamp = generation
        let engine = document.engine
        let ids = document.state.layers.map(\.id)
        reports = []
        unavailable = 0
        loading = !ids.isEmpty
        guard loading else { return }
        task = Task { [weak self] in
            let (records, failures) = await Task.detached(priority: .utility) {
                var records: [CatalogLayerSourceReport] = []
                var failures = 0
                for id in ids {
                    do {
                        guard let json = try engine.layerSource(layerId: id) else { continue }
                        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: json)
                        if report.layerId == id { records.append(report) } else { failures += 1 }
                    } catch { failures += 1 }
                }
                return (records, failures)
            }.value
            guard let self, generation == stamp, !Task.isCancelled else { return }
            reports = records
            unavailable = failures
            loading = false
        }
    }

    func matching(_ id: String) -> [CatalogLayerSourceReport] {
        reports.filter { $0.snapshot.datasetId == id }
    }

    func settle() async { await task?.value }
}

struct StudioProductCoverage: View {
    let inventory: StudioProductInventory
    let dataset: String

    var body: some View {
        let existing = inventory.matching(dataset)
        if inventory.loading {
            Text("Checking layer sources…").foregroundStyle(.secondary)
        } else {
            if existing.isEmpty {
                Text(inventory.unavailable == 0 ? "No matching Catalog receipt in this map"
                     : "Existing coverage could not be verified").foregroundStyle(.secondary)
            }
            ForEach(existing) { report in
                let s = report.snapshot
                VStack(alignment: .leading, spacing: 3) {
                    Label(report.layerName, systemImage: "square.stack.3d.up").fontWeight(.medium)
                    Text("\(CatalogText.release(s.release)) · \(LayerSourceText.delivered(s))")
                    if let bounds = s.deliveredArea {
                        Text("Delivered · \(CatalogText.bounds(bounds))")
                    } else {
                        Text("Delivered extent unknown. Requested \(CatalogText.bounds(s.requestedArea.bounds))")
                    }
                }.accessibilityElement(children: .combine)
            }
            if inventory.unavailable > 0 {
                Label("Couldn’t inspect \(inventory.unavailable) layer sources", systemImage: "exclamationmark.triangle")
            }
        }
    }
}

/// Review the grouped publication in the same order the engine will run
/// it. The customized and suggested flows share the same review gate.
struct StudioBasemapPlan: View {
    @Bindable var model: CatalogRecipeModel
    @Environment(\.dismiss) private var dismiss
    @AccessibilityFocusState private var readingTitle: Bool
    @FocusState private var titleFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                StudioHeading(model.plan?.groupName ?? "Basemap", isTarget: true)
                    .focusable().focused($titleFocused)
                    .accessibilityFocused($readingTitle)
                Spacer()
                if let total = model.totalDownload {
                    Text(model.plan?.totalDownloadBytes.value == nil ? "Download size unknown" : "Download · \(total)")
                        .font(.callout).foregroundStyle(.secondary).help(total)
                }
            }.padding(16)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let plan = model.plan {
                        Text(CatalogText.area(plan.area)).font(.callout).foregroundStyle(.secondary)
                        Text("\(plan.roles.count) planned roles · \(plan.missingRoles.count) unavailable")
                            .fontWeight(.medium)
                        Text(plan.roles.map(\.title).joined(separator: "  ·  "))
                        Text("Moves reused layers into the group and adds working copies of new sources. Sources only update when you request a refresh. Provider fees are unknown.")
                            .font(.callout).foregroundStyle(.secondary)
                        ForEach(plan.roles, id: \.role) { role in
                            Divider()
                            VStack(alignment: .leading, spacing: 5) {
                                StudioHeading(role.title)
                                if let request = role.plan {
                                    Text("\(request.layerName) · \(CatalogText.release(request.release))")
                                    Text("\(request.title) · \(CatalogText.licence(request.licence))")
                                    let source = model.sources[role.datasetId]
                                    if let detail = request.requestedDetail { Text("Requested · \(detail)") }
                                    if let source {
                                        Text(CatalogPlanForm.result(request, isRaster: source.geometry.isRaster))
                                    } else {
                                        Text("Output · \(request.result) · \(request.clip ? "limited to area" : "full copy")")
                                    }
                                    if let credit = request.attribution { Text("Credit · \(credit)") }
                                    if source?.attributionRequired == true && request.attribution == nil {
                                        Text("Credit required · consult provider terms")
                                    }
                                    ForEach(request.licence.restrictions, id: \.self) { Text($0) }
                                    ForEach(CatalogPlanForm.networkRows(request), id: \.title) { row in
                                        LabeledContent(row.title, value: row.value)
                                    }
                                    Text(CatalogPlanForm.networkNote(request)).foregroundStyle(.secondary)
                                    ForEach(CatalogPlanForm.estimateRows(request), id: \.title) { row in
                                        LabeledContent(row.title, value: row.value)
                                    }
                                }
                                if let local = role.local {
                                    let line = CatalogRecipeModel.line(role)
                                    Text("\(line.dataset) · \(line.licence) · \(line.download)")
                                    if let credit = local.credit { Text("Credit · \(credit)") }
                                } else if role.choice?.kind == "omit" {
                                    Text(CatalogRecipeModel.line(role).download)
                                }
                                if let missing = role.missing {
                                    Label(missing, systemImage: "exclamationmark.triangle")
                                }
                                StudioProductCoverage(inventory: model.inventory, dataset: role.datasetId)
                            }.font(.callout).textSelection(.enabled)
                        }
                    } else if !model.isPlanning {
                        Text(model.error ?? "No recipe fits this area.")
                    }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(16)
            }
            Divider()
            VStack(alignment: .leading, spacing: 8) {
                if model.isPlanning { Text("Updating the plan…").font(.callout) }
                else if let message = model.addError ?? model.addDisabledReason {
                    Text(message).font(.callout).foregroundStyle(.secondary)
                }
                if let plan = model.plan, model.reviewedID == plan.recipePlanId,
                   plan.acquirable, model.downloadsRegionalOSM {
                    Toggle("Download the whole Liechtenstein file when I choose Add Basemap", isOn: Binding(
                        get: { model.confirmedOSMPlan == plan.recipePlanId },
                        set: { model.confirmedOSMPlan = $0 ? plan.recipePlanId : nil }
                    ))
                }
                HStack {
                    Toggle("Keep completed layers if roles fail or are missing", isOn: $model.keepCompleted)
                        .toggleStyle(.checkbox)
                    Spacer()
                    Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                    if let plan = model.plan, model.reviewedID == plan.recipePlanId {
                        Button("Add Basemap") {
                            if model.add() != nil { dismiss() }
                        }.buttonStyle(.borderedProminent).disabled(!model.canAdd)
                    } else {
                        Button("Review group") { model.review() }
                            .disabled(model.isPlanning || model.plan == nil)
                    }
                }
            }.padding(16)
        }.frame(width: 704, height: 416)
        .onAppear { titleFocused = true; readingTitle = true }
    }
}
