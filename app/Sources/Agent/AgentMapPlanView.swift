// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import SwiftUI

/// Reviewable intentions only. A manual assignment is never a completion.
struct AgentMapPlanView: View {
    let plan: MapWorkflowPlan
    let changeManual: (MapWorkflowPlan.Step) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Plan · \(output)").font(.headline)
            if let stop = plan.stop {
                Label(stop.message.replacingOccurrences(of: "request a fresh brief", with: "use Check Map Again"),
                      systemImage: "exclamationmark.triangle")
                    .fixedSize(horizontal: false, vertical: true)
            }
            ForEach(Array(plan.steps.enumerated()), id: \.element.id) { index, step in
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text("\(index + 1)").monospacedDigit().foregroundStyle(.secondary)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(step.title).fixedSize(horizontal: false, vertical: true)
                        if let skill = step.skill {
                            Text("Planned skill · \(skill.id) v\(skill.version)")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        if let binding = step.binding {
                            DisclosureGroup("Show IDs") {
                                Text(ids(binding)).textSelection(.enabled).font(.caption.monospaced())
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        } else {
                            HStack {
                                if step.mode == .review { Text("Review").foregroundStyle(.secondary) }
                                Button(manualTitle(step)) { changeManual(step) }
                                    .help("Change who will do this step. The result must still be verified.")
                            }
                        }
                    }
                }
            }
            if plan.steps.contains(where: { $0.mode == .manual }) {
                Text("Manual steps still need a verified result.").foregroundStyle(.secondary)
            }
        }.font(.callout)
    }

    private func manualTitle(_ step: MapWorkflowPlan.Step) -> String {
        if step.id == .catalogProposal {
            return step.mode == .manual ? "Reconsider Fetch" : "Decline Fetch"
        }
        return step.mode == .manual ? "By hand ✓" : "Do by hand"
    }

    private var output: String {
        switch plan.target {
        case .mapForm: "Map form"
        case .pagePDF: "PDF page"
        case .pagePNG: "PNG page"
        case .pageSVG: "SVG page"
        case .rasterMap: "PNG map"
        case .svgMap: "SVG map"
        default: "Map"
        }
    }

    private func ids(_ binding: MapWorkflowPlan.Binding) -> String {
        switch binding {
        case .measure(let recommendation):
            "Layer \(recommendation.source.layerID)\nGeometry \(recommendation.source.geometry)\nRevision \(recommendation.source.revision)"
        case .layers(let ids): ids.joined(separator: "\n")
        case .elevation(let layerID, let sourceIDs):
            "Layer \(layerID)\nSources\n" + sourceIDs.joined(separator: "\n")
        case .page(let id): "Page \(id)"
        case .frame(let pageID, let id): "Page \(pageID)\nFrame \(id)"
        }
    }
}
