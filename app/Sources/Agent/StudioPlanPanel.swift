// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import SwiftUI

/// A short summary of evidence, never a separate progress counter.
extension AgentMapBrief {
    func nextStep(at revision: Int, selection: Set<String> = []) -> String {
        guard context.revision == UInt64(clamping: revision) else { return "Map changed · Check sources again" }
        if let question { return question }
        // The Ask bar remains visible when the brief’s change observers are unmounted.
        if request.asksAboutForm {
            guard let form else { return "Confirm the measure and fields" }
            guard selection == [form.source.layerID] else { return "Selection changed · Check Map Again" }
        }
        guard let plan else { return "Choose the first output" }
        if let step = plan.steps.first(where: { $0.binding == nil }) {
            if step.id == .catalogProposal, step.mode == .manual { return "Fetch declined · Supply elevation manually" }
            return step.mode == .manual ? "By hand · " + step.title : step.title
        }
        return plan.stop?.message ?? "Review sources"
    }
}

extension MapWorkflowReview {
    func needsRecheck(at liveRevision: Int) -> Bool {
        switch phase {
        case .suggested, .dataReady, .waitingForApply, .applied, .reviewed, .currentDesign:
            revision != UInt64(clamping: liveRevision)
        default:
            false
        }
    }

    func checkpoint(at liveRevision: Int) -> String {
        if needsRecheck(at: liveRevision) { return "Map changed · Check the current sources and review again" }
        if needsCheck { return "Saved workflow · Recheck the map before continuing" }
        return switch phase {
        case .suggested: "Source suggested · Awaiting review"
        case .adding: "Waiting for the selected import"
        case .dataReady: "Verified input · \(layers.count) layer(s) at revision \(revision)"
        case .designing: "Preparing the design"
        case .currentDesign: "Review the current design and any manual edits"
        case .coverage: "Area changed · Check source coverage"
        case .waitingForApply: "Design staged · Awaiting review"
        case .applied: "Applied at revision \(revision) · Check the map"
        case .reviewed: "Review recorded · Choose destination"
        case .exporting: "Waiting for the export result"
        case .exported: "PNG verified · Revision \(revision)"
        case .blocked: reason ?? "Review required"
        case .cancelled: "Continuation cancelled · Check History for issued work"
        }
    }
}

/// The brief and the transcript use the same session. A plan is never a second composer.
struct StudioPlanPanel: View {
    let model: AgentChatModel
    let document: MapDocument
    let returnToAsk: () -> Void
    @State private var transcript = false

    private var canShowPlan: Bool {
        (model.mapBrief != nil || model.displayedWorkflow != nil) && model.approval == nil &&
        model.nativeInput == nil && model.question == nil
    }

    var body: some View {
        VStack(spacing: 0) {
            if canShowPlan {
                Picker("Assistant view", selection: $transcript) {
                    Text("Plan").tag(false)
                    Text("Conversation").tag(true)
                }
                .labelsHidden().pickerStyle(.segmented).padding(12)
                Divider()
            }
            if canShowPlan && !transcript {
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        if let message = model.unavailable {
                            Label(message, systemImage: "exclamationmark.triangle").font(.callout)
                        }
                        if let review = model.displayedWorkflow, !model.busy {
                            MapWorkflowReviewView(review: review, model: model, document: document).id(review.id)
                        }
                        if let brief = model.mapBrief {
                            AgentMapBriefView(model: model, brief: brief, revision: document.state.revision, document: document)
                                .id(brief.origin.originalEventID)
                        }
                    }
                    .padding(14).frame(maxWidth: .infinity, alignment: .leading)
                }
                Divider()
                HStack {
                    Text(model.busy ? model.activity : "Revision \(document.state.revision)")
                        .font(.caption).foregroundStyle(.secondary)
                    Spacer()
                    if model.canStop { Button("Stop") { model.stop() } }
                    Button("Back to Ask", action: returnToAsk)
                }.controlSize(.small).padding(10)
            } else {
                AgentChatPanel(model: model, document: document, returnToAsk: returnToAsk)
            }
        }.frame(width: 408, height: 446)
    }
}

/// Catalog metadata explains the available playbooks. Only the runner can
/// report a read, and only a matched tool or job result can verify work.
struct StudioSkillList: View {
    let brief: AgentMapBrief

    var body: some View {
        DisclosureGroup("Spatial skills (\(SkillCatalog.entries.count))") {
            VStack(alignment: .leading, spacing: 8) {
                Text("Reference only · \(brief.evidence.scope.name) · Opening a skill runs nothing.")
                    .foregroundStyle(.secondary)
                ForEach(SkillCatalog.entries, id: \.id) { entry in
                    let identity = entry.identity
                    DisclosureGroup(identity.id + "  v" + identity.version) {
                        VStack(alignment: .leading, spacing: 5) {
                            Text(entry.purpose)
                            if let example = entry.positiveRequests.first {
                                Text("“\(example)”").foregroundStyle(.secondary)
                            }
                            if !brief.evidence.scope.isFull && entry.scope == .full {
                                Text("Requires Full Agent")
                            }
                            Text(identity.sha256).font(.caption2.monospaced()).textSelection(.enabled)
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }.padding(.top, 5)
        }.font(.callout)
    }
}
