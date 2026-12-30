// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

// Board 04 (native concept v0.2, design/native-v0.2/boards/04-catalog.jpg):
// the top card of "Suggested for This Map". Presentation ported from the
// concept's DatasetRow (icon, title, provider line, licence badge, estimate,
// sparkles reason); every value comes from the engine's recipe plan (#361).

/// A suggested basemap: its roles, what is missing, Keep completed layers
/// and Add Basemap. The job then runs in the existing `CatalogJobCard`.
@MainActor
struct CatalogRecipeCard: View {
    @Bindable var model: CatalogRecipeModel
    let summary: CatalogRecipeSummary

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: "square.stack.3d.up.fill")
                    .font(.system(size: 15, weight: .semibold)).foregroundStyle(.white)
                    .frame(width: 32, height: 32)
                    .background(Color.accentColor.gradient, in: .rect(cornerRadius: 8))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 3) {
                    Text(summary.title).font(.body.weight(.medium))
                    Text("Basemap · \(summary.roles.count) layers in one group")
                        .font(.caption).foregroundStyle(.secondary)
                    Label(summary.summary, systemImage: "sparkles")
                        .font(.caption).foregroundStyle(.secondary).lineLimit(3)
                }
            }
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
            if let error = model.error { StudioNotice(text: error, isError: true) }
            Button("Review Basemap…") { model.reviewing = true }
                .disabled(model.plan == nil || model.isPlanning)
                .help("Inspect roles, existing coverage and transfers before adding")
            if let plan = model.plan {
                CatalogJobCard(model: model.document.catalogJobs, stages: plan.stages,
                               operations: [NetworkJobPresentation.recipeOperationID])
            }
        }
        .padding(.vertical, 4)
    }
}
