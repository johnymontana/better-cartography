// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct CatalogOvertureOptions: Codable, Equatable, Sendable {
    var fields: [String]
    var split: Bool
}

struct CatalogOvertureSubset: Codable, Equatable, Sendable {
    var options: CatalogOvertureOptions
    var localSha256: String
}

/// User choices are projected through the selected edition's descriptor.
/// The engine validates, orders and binds the resulting fields to the plan.
@MainActor
struct CatalogOvertureFields: View {
    let model: CatalogSearchModel
    let descriptor: CatalogDatasetDescriptor
    let plan: CatalogAcquisitionPlan

    private var all: [String] { descriptor.columns.map(\.name) }
    private var optional: [String] { all.filter { $0 != "id" && $0 != "geometry" } }
    private var fields: [String] { model.overture?.fields ?? all }
    private var split: Bool { model.overture?.split ?? false }

    private func update(_ names: [String], split: Bool) {
        let chosen = all.filter { $0 == "id" || $0 == "geometry" || names.contains($0) }
        model.setOverture(chosen == all && !split ? nil : .init(fields: chosen, split: split))
    }

    private func binding(_ name: String) -> Binding<Bool> {
        Binding(get: { fields.contains(name) }, set: { enabled in
            update(enabled ? fields + [name] : fields.filter { $0 != name }, split: split)
        })
    }

    var body: some View {
        Section("Overture fields") {
            LabeledContent("Always included", value: "id, geometry")
            if !optional.isEmpty {
                HStack {
                    Button(descriptor.id == "overture.buildings" ? "Outlines Only" : "Geometry Only") {
                        update([], split: split)
                    }
                    Button("All Fields") { update(all, split: split) }
                }
                .controlSize(.small)
                ForEach(optional, id: \.self) { name in
                    Toggle(name, isOn: binding(name)).toggleStyle(.checkbox)
                }
            }
            Toggle("Split dense row groups", isOn: Binding(
                get: { split }, set: { update(fields, split: $0) }))
            Text("Split uses smaller local batches. Select a smaller area or fewer fields to reduce downloads.")
                .font(.caption).foregroundStyle(.secondary)
            if let budget = plan.transfer?.checkpointBudget {
                LabeledContent("Download limit", value: CatalogText.bytes(budget.bodyBytes))
            }
            Text(CatalogText.estimate(plan.estimates.downloadBytes, unit: CatalogText.bytes))
                .font(.caption).fixedSize(horizontal: false, vertical: true)
            Text("Preview tiles are for inspection only. Add imports GeoParquet features.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }
}
