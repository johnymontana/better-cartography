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
            ForEach(model.roleLines) { line in
                VStack(alignment: .leading, spacing: 1) {
                    Text("\(line.title) · \(line.dataset)").font(.caption.weight(.medium))
                    Text("\(line.licence) · \(line.download)")
                        .font(.caption2).foregroundStyle(.secondary).lineLimit(2)
                }
                .accessibilityElement(children: .combine)
            }
            if let plan = model.plan, !plan.missingRoles.isEmpty {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Missing").font(.caption.weight(.semibold)).foregroundStyle(.orange)
                    ForEach(plan.missingRoles, id: \.role) { missing in
                        Text("\(missing.role): \(missing.reason)")
                            .font(.caption2).foregroundStyle(.secondary).lineLimit(3)
                    }
                }
                .accessibilityElement(children: .combine)
            }
            if let total = model.totalDownload {
                Text("Download \(total)").font(.caption).foregroundStyle(.secondary)
            }
            Toggle("Keep completed layers", isOn: $model.keepCompleted)
                .toggleStyle(.checkbox).font(.caption)
                .help("If a layer fails or cannot be added, add the others as a partial group. Off: all or nothing.")
            HStack {
                if let reason = model.addDisabledReason ?? model.addError {
                    Text(reason).font(.caption2).foregroundStyle(.orange).lineLimit(3)
                }
                Spacer()
                Button("Add Basemap") { model.add() }
                    .disabled(!model.canAdd)
                    .accessibilityLabel("Add Basemap \(summary.title)")
            }
            if let plan = model.plan {
                CatalogJobCard(model: model.document.catalogJobs, stages: plan.stages,
                               operations: [NetworkJobPresentation.recipeOperationID])
            }
        }
        .padding(.vertical, 4)
    }
}
