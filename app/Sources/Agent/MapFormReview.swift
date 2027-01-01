// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import SwiftUI

extension MapForm {
    var sourceID: String? {
        guard case .ready(let source) = self else { return nil }
        return "\(source.layerID)/\(source.revision)"
    }
}

/// A choice belongs to this schema, layer and revision. Only the confirmed
/// fields appear in the plan. Closing the brief never dispatches an edit.
struct MapFormReview: View {
    let model: AgentChatModel
    let brief: AgentMapBrief
    let document: MapDocument
    @State private var choice = MapForm.Choice()

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Choose a map form").font(.headline)
            if !brief.request.audience.isEmpty { LabeledContent("Audience", value: brief.request.audience) }
            switch brief.evidence.mapForm {
            case .blocked(let message): Text(message)
            case .ready(let source):
                if !model.includesSelection || document.state.selectedLayerIDs != [source.layerID] ||
                    UInt64(clamping: document.state.revision) != source.revision {
                    Label("Selection or data changed. Use Check Map Again.", systemImage: "exclamationmark.triangle")
                } else {
                    LabeledContent("Selected layer", value: String(source.layerName.prefix(80)))
                    Text("Sample geometry · \(source.geometry) · revision \(source.revision)")
                        .font(.caption).foregroundStyle(.secondary)
                    if let recommendation = brief.form, let plan = brief.plan {
                        Text(recommendation.reason)
                        Text(recommendation.limitation).foregroundStyle(.secondary)
                        Text(recommendation.alternative)
                        AgentMapPlanView(plan: plan) { model.toggleManualStep($0) }
                        Text("Review values, geometry and units before styling.").font(.caption)
                        Button("Change measure") {
                            choice = recommendation.choice
                            choice.changeDirection = false
                            model.clearMapForm()
                        }
                    } else {
                        fields(source)
                    }
                }
            case nil: Text("Check the selected layer again.")
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .onChange(of: document.state.selectedLayerIDs) { _, _ in model.clearMapForm() }
        .onChange(of: document.state.revision) { _, _ in model.clearMapForm() }
        .onChange(of: model.includesSelection) { _, _ in model.clearMapForm() }
    }

    @ViewBuilder private func fields(_ source: MapForm.Source) -> some View {
        Picker("Compare", selection: $choice.measure) {
            Text("Choose a measure").tag(MapForm.Measure?.none)
            ForEach(MapForm.Measure.allCases, id: \.self) { measure in
                Text(measure.rawValue).tag(Optional(measure))
            }
        }
        .onChange(of: choice.measure) { _, measure in choice = .init(measure: measure) }
        if let measure = choice.measure {
            let columns = measure == .category ? source.categories : source.numeric
            field(measure == .share ? "Part" : "Value", names: columns, selection: $choice.value)
                .onChange(of: choice.value) { _, value in
                    if value == choice.denominator { choice.denominator = "" }
                }
            if measure == .share {
                field("Whole", names: source.numeric.filter { $0 != choice.value }, selection: $choice.denominator)
            }
            if measure != .category {
                TextField("Units, e.g. housing units", text: $choice.units).textFieldStyle(.roundedBorder)
            }
            if let requested = MapForm.preference(brief.request.original), requested != measure.method {
                Text("Requested treatment · \(requested)")
                Toggle("Switch to \(measure.method)", isOn: $choice.changeDirection)
            }
        }
        switch source.review(choice, request: brief.request.original) {
        case .failure(let stop): Text(stop.message).font(.callout).foregroundStyle(.secondary)
        case .success(let proposal):
            Text(proposal.expression).font(.callout)
            Button("Confirm measure") {
                model.confirmMapForm(choice, for: source, document: document)
            }.buttonStyle(.borderedProminent)
        }
    }

    private func field(_ label: String, names: [String], selection: Binding<String>) -> some View {
        Picker(label, selection: selection) {
            Text("Choose a field").tag("")
            ForEach(names, id: \.self) { name in Text(name).tag(name) }
        }
    }
}
