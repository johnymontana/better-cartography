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
                Text("No matching Catalog receipt in this map").foregroundStyle(.secondary)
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
/// it. This is the only Add action for the suggested recipe.
struct StudioBasemapPlan: View {
    @Bindable var model: CatalogRecipeModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                StudioHeading(model.plan?.groupName ?? "Basemap", isTarget: true)
                Spacer()
                if let total = model.totalDownload {
                    Text("Download · \(total)").font(.caption).foregroundStyle(.secondary).lineLimit(2).help(total)
                }
            }.padding(16)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let plan = model.plan {
                        Text(CatalogText.area(plan.area)).font(.callout).foregroundStyle(.secondary)
                        Text("\(plan.roles.count) planned roles · \(plan.missingRoles.count) unavailable")
                            .fontWeight(.medium)
                        ForEach(plan.roles, id: \.role) { role in
                            Divider()
                            VStack(alignment: .leading, spacing: 5) {
                                StudioHeading(role.title)
                                if let request = role.plan {
                                    Text("\(request.layerName) · \(CatalogText.release(request.release))")
                                    Text("\(request.title) · \(CatalogText.licence(request.licence))")
                                    Text("\(request.destination.destinationHost) · \(request.destination.sends)")
                                    Text("Download · \(CatalogRecipeModel.line(role).download)")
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
                HStack {
                    Toggle("Keep completed layers if a role fails", isOn: $model.keepCompleted)
                        .toggleStyle(.checkbox)
                    Spacer()
                    Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                    Button("Add Basemap") {
                        if model.add() != nil { dismiss() }
                    }.buttonStyle(.borderedProminent).disabled(!model.canAdd)
                }
            }.padding(16)
        }.frame(width: 704, height: 416)
    }
}
