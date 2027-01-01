// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import SwiftUI

/// COLLAB-002. Keep the working brief in the Assistant inspector's own
/// scroll view. Corrections affect local conversation history only.
struct AgentMapBriefView: View {
    let model: AgentChatModel
    let brief: AgentMapBrief
    let revision: Int
    let document: MapDocument
    @State private var editing = false
    @State private var choosingLabel = false

    private var current: Bool {
        model.mapBrief?.origin == brief.origin && model.conversationID == brief.conversationID
    }
    private var stale: Bool { brief.context.revision != UInt64(clamping: revision) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Label("Map brief", systemImage: "map").font(.headline)
                Spacer()
                Button("Edit…") { editing = true }
                Button("Close") { if current { model.closeBrief() } }
            }
            Text(brief.request.original).textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
            Text(model.displayedWorkflow == nil ? "Planning only · No map edits" : "Original brief · Close the workflow to revise")
                .font(.caption).foregroundStyle(.secondary)
            if stale {
                Label("Map changed since revision \(brief.context.revision). Check it again to include manual edits.",
                      systemImage: "exclamationmark.triangle").font(.callout)
            }
            if model.displayedWorkflow == nil {
                HStack {
                    Button("Check Map Again") { if current { model.refreshBrief(brief.origin) } }
                        .help("Update the plan from this document without repeating a request or starting a job.")
                        .disabled(!model.canResume)
                    Button("Review in Catalog") {
                        guard current else { return }
                        (document.windowForSheet?.windowController as? MapWindowController)?.showCatalog()
                    }
                    .help("Browse the local index without submitting the brief or starting a download. Return to the map and press ⌘K to review the plan.")
                }
            }
            if brief.request.asksAboutForm {
                MapFormReview(model: model, brief: brief, document: document)
                    .id(brief.evidence.mapForm?.sourceID)
            } else if brief.request.concernsPopulation {
                if let question = brief.question { Text(question).bold() }
                else { Text("Population measure").font(.subheadline.bold()) }
                HStack {
                    ForEach(MapBriefRequest.Measure.allCases, id: \.self) { measure in
                        Button {
                            if current { model.chooseBriefMeasure(measure) }
                        } label: {
                            let title = measure == .density ? "Density" : "Totals"
                            if brief.request.measure == measure { Label(title, systemImage: "checkmark") }
                            else { Text(title) }
                        }
                    }
                }
            }
            if brief.offersHikingGuide {
                Text("Which valley and audience? Edit the brief and choose PDF. Frame the area on the map before comparing sources.")
                    .font(.callout)
                Button("Guide me through the hiking map") {
                    if current { model.startHike(brief, document: document) }
                }.disabled(stale || !brief.hikingReady || !model.canResume)
            } else if !brief.request.asksAboutForm, let plan = brief.plan {
                AgentMapPlanView(plan: plan, changeManual: { step in
                    if current && !stale { model.toggleManualStep(step) }
                }).disabled(stale || model.displayedWorkflow != nil)
                if model.displayedWorkflow == nil, plan.stop == .missing(.elevation),
                   plan.steps.last?.id == .catalogProposal, plan.steps.last?.mode != .manual {
                    Button("Get elevation for this map") {
                        if current { model.requestBriefData(brief) }
                    }.disabled(stale || !model.canResume)
                }
                if model.displayedWorkflow == nil, VisitorPageReview(brief: brief, plan: plan) != nil {
                    Button("Start visitor PDF review") {
                        if current { model.startVisitor(plan, document: document) }
                    }.disabled(stale || !model.canResume)
                } else if model.displayedWorkflow == nil, MapWorkflowReview(plan: plan) != nil {
                    Button("Prepare design for review") {
                        if current { model.startBriefDesign(plan, document: document) }
                    }.disabled(stale || !model.canResume)
                }
                Divider()
            }
            if !brief.request.asksAboutForm {
                summary
                Divider()
                pins
            }
            if brief.request.planTarget == nil && brief.question == nil {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Which file should we plan first?").font(.subheadline.bold())
                    if let suggestion = brief.suggestedFormat {
                        Text("Local model suggests \(suggestion.rawValue).").font(.callout)
                    }
                    HStack {
                        ForEach(MapBriefRequest.Format.allCases, id: \.self) { format in
                            Button(format.rawValue) { if current { model.chooseBriefFormat(format) } }
                        }
                        Button("Ask model…") { if current { model.suggestBriefFormat() } }
                            .help("Ask the selected local model for a format suggestion")
                    }
                }.disabled(stale)
            }
            sources
            StudioSkillList(brief: brief)
            if !brief.corrections.isEmpty {
                DisclosureGroup("Corrections (\(brief.corrections.count))") {
                    ForEach(brief.corrections.indices, id: \.self) { index in
                        Text(brief.corrections[index]).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }.font(.callout)
            }
        }
        .controlSize(.small)
        .disabled(model.busy || model.loadingHistory || model.displayedWorkflow != nil)
        .sheet(isPresented: $editing) {
            BriefEditor(request: brief.request) { updated in
                if current { model.updateBrief(updated) }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Map brief")
    }

    private var summary: some View {
        let request = brief.request
        return VStack(alignment: .leading, spacing: 8) {
            LabeledContent("Purpose", value: request.purpose.isEmpty ? "Unspecified" : request.purpose)
            LabeledContent("Audience", value: request.audience.isEmpty ? "Unspecified" : request.audience)
            LabeledContent("Area", value: request.area.isEmpty ? "Unspecified" : request.area)
            LabeledContent("Medium", value: request.medium.isEmpty ? "Unspecified" : request.medium)
            if !request.constraints.isEmpty { LabeledContent("Keep", value: request.constraints) }
            Text(request.orientation == nil ? "Suggested orientation" : "Orientation")
                .font(.caption).foregroundStyle(.secondary)
            Picker("Page orientation", selection: Binding(get: { brief.orientation }, set: { value in
                if current { model.changeBriefOrientation(value) }
            })) {
                Text("Portrait").tag("Portrait")
                Text("Landscape").tag("Landscape")
            }.labelsHidden().pickerStyle(.segmented)
        }.fixedSize(horizontal: false, vertical: true)
    }

    private var pins: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Keep in place").font(.subheadline.bold())
                Spacer()
                Button("Pin a label…") { choosingLabel = true }
                    .disabled(stale || brief.labels.isEmpty)
                    .popover(isPresented: $choosingLabel) {
                        BriefLabels(brief: brief) { label in
                            if current && !stale { model.toggleBriefPin(label) }
                            choosingLabel = false
                        }
                    }
            }
            ForEach(brief.pins) { label in
                HStack {
                    Label(label.text, systemImage: "pin.fill").lineLimit(1)
                    Spacer()
                    Button("Unpin") { if current { model.toggleBriefPin(label) } }
                        .accessibilityLabel("Unpin \(label.text)")
                }.help(label.id)
            }
            Text(brief.labels.isEmpty ? "No labels in the last map drawing." : "Pins apply to this brief only.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    private var sources: some View {
        let context = brief.context
        let extent = context.view.extent
        return VStack(alignment: .leading, spacing: 6) {
            DisclosureGroup("Map sources (\(context.layers.count))") {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Revision \(context.revision) · \(context.crs)")
                    if let page = context.page, page.sizePt.count == 2 {
                        Text("\(page.name) · \(page.sizePt[0]) × \(page.sizePt[1]) pt")
                        Text(page.id).font(.caption.monospaced()).textSelection(.enabled)
                    }
                    let selection = context.selection
                    if !selection.features.isEmpty {
                        Text("Selected features").bold()
                        Text(selection.features.map { "\($0.layerID)/\($0.featureID)" }.joined(separator: "\n"))
                            .font(.caption.monospaced()).textSelection(.enabled)
                    }
                    if !selection.labels.isEmpty {
                        Text("Selected labels").bold()
                        Text(selection.labels.map { "\($0.layerID)/\($0.featureID)" }.joined(separator: "\n"))
                            .font(.caption.monospaced()).textSelection(.enabled)
                    }
                    if let art = selection.art, !art.isEmpty {
                        Text("Selected artwork").bold()
                        Text(art.map(\.id).joined(separator: "\n")).font(.caption.monospaced()).textSelection(.enabled)
                    }
                    Text("Map bounds \(extent.minX), \(extent.minY) to \(extent.maxX), \(extent.maxY)")
                    if let scale = context.view.scaleDenominator {
                        Text("Scale 1∶\(scale.formatted(.number.precision(.fractionLength(0))))")
                    }
                    ForEach(context.layers) { layer in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(layer.name).lineLimit(2)
                            Text(layer.id).font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                            HStack {
                                Text(layer.kind)
                                if layer.selected { Text("Selected") }
                                if !layer.visible { Text("Hidden") }
                                if let lock = context.locks.first(where: { $0.id == layer.id }) {
                                    Text("Locked").help("Held by \(lock.holderId)")
                                }
                                if layer.assistantProtected { Text("Protected") }
                            }.font(.caption)
                        }
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            if !context.layers.isEmpty {
                Text(context.layers.map(\.name).joined(separator: ", ")).lineLimit(2)
                    .font(.caption).foregroundStyle(.secondary)
            }
            let overrides = brief.labels.filter(\.overridden).count
            Text("\(context.locks.count) locked · \(overrides) adjusted labels in view")
                .font(.caption).foregroundStyle(.secondary)
            if !context.activeConstraints.isEmpty {
                Text("Active constraints").bold()
                ForEach(context.activeConstraints) { constraint in Text(constraint.text) }
            }
        }
    }
}

private struct BriefLabels: View {
    let brief: AgentMapBrief
    let select: (AgentMapBrief.Label) -> Void
    @State private var query = ""

    var body: some View {
        VStack(alignment: .leading) {
            TextField("Find a visible label", text: $query)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 8) {
                    ForEach(brief.labels.filter { query.isEmpty || $0.text.localizedCaseInsensitiveContains(query) }) { label in
                        Button { select(label) } label: {
                            VStack(alignment: .leading) {
                                Label(label.text, systemImage: brief.pins.contains(label) ? "pin.fill" : "pin")
                                    .lineLimit(1)
                                let layer = brief.context.layers.first { $0.id == label.layerID }
                                Text("\(layer?.name ?? label.layerID) · \(label.featureID)")
                                    .font(.caption).foregroundStyle(.secondary).lineLimit(1)
                            }.frame(maxWidth: .infinity, alignment: .leading)
                        }.buttonStyle(.plain).help(label.id)
                    }
                }
            }
        }.padding(12).frame(width: 260, height: 280)
    }
}

private struct BriefEditor: View {
    @State var request: MapBriefRequest
    let save: (MapBriefRequest) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let containsKey = [request.purpose, request.audience, request.area, request.medium, request.constraints]
            .contains { CatalogFirmsReport.containsKeyPath($0) }
        VStack(alignment: .leading, spacing: 16) {
            Text("Edit map brief").font(.headline)
            Form {
                TextField("Purpose", text: $request.purpose)
                TextField("Audience", text: $request.audience)
                TextField("Area", text: $request.area)
                TextField("Medium", text: $request.medium)
                TextField("Keep unchanged", text: $request.constraints, axis: .vertical).lineLimit(1...4)
            }
            if containsKey {
                Text(CatalogFirmsReport.keyHint).font(.caption).foregroundStyle(.orange)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Update brief") { save(request); dismiss() }.keyboardShortcut(.defaultAction)
                    .disabled(containsKey)
            }
        }.padding(20).frame(width: 410)
    }
}
