// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation
import SwiftUI

struct CatalogACSRequest: Codable, Equatable, Sendable {
    var boundaryId = "census.county-2024-20m"
    var estimate = "B01003_001E"
    var denominator: String?
    var comparisonEndYear: Int?
}

struct CatalogACSStatus: Decodable, Sendable {
    struct Variable: Decodable, Sendable {
        let label, estimate, margin, estimateAnnotation, marginAnnotation: String

        var fields: String { [estimate, margin, estimateAnnotation, marginAnnotation].joined(separator: " · ") }
    }

    struct Plan: Decodable, Sendable {
        let request: CatalogACSRequest
        let level, key, period, credit, notice, uncertainty, disclosure: String
        let alternatives: [Variable]
        let variable: Variable
        let denominator: Variable?
        let overlaps: Bool
    }

    struct Target: Decodable, Sendable {
        let layerId, name: String

        // Imported copies can have identical names. Keep the identifier
        // visible even when the picker truncates a long title.
        var choice: String { "\(layerId.prefix(8)) · \(name)" }
    }

    let plan: Plan
    let boundaries: [Target]
    let connected: Bool
    let next: String
}

struct CatalogACSPreview: Decodable, Sendable {
    struct Counts: Decodable, Sendable {
        let matched, duplicateBoundaries, duplicateEstimates, unmatchedBoundaries, unmatchedEstimates: Int
        let suppressed, missing, zero, zeroDenominator, usable, unavailableMargin: Int
    }
    struct Record: Decodable, Sendable {
        struct Estimate: Decodable, Sendable {
            let annotation, marginAnnotation: String?
        }
        let geoid, status: String
        let mapped, uncertainty: Double?
        let estimate: Estimate
    }

    struct Entry: Decodable, Identifiable, Sendable {
        let id, label, color: String
    }

    let id, layerId, source: String
    let plan: CatalogACSStatus.Plan
    let counts: Counts
    let examples: [Record]
    let classes: [Entry]
    let unmatched: [String]
    let blocked: String?
}

@MainActor @Observable
final class CatalogACSModel {
    private(set) var request = CatalogACSRequest()
    private(set) var status: CatalogACSStatus?
    private(set) var preview: CatalogACSPreview?
    private(set) var target = ""
    private(set) var loading = false
    private(set) var error: String?
    private(set) var receipt: String?
    @ObservationIgnored private var sequence: UInt64 = 0
    @ObservationIgnored private var control: ServiceDescribeControl?
    @ObservationIgnored private var owner: DocumentLifecycleControl?

    func cancel() {
        sequence &+= 1
        control?.cancel()
        control = nil
        loading = false
        preview = nil
        owner = nil
        error = nil
    }

    func select(_ layer: String) {
        cancel()
        receipt = nil
        target = layer
    }

    func choose(_ value: CatalogACSRequest) {
        cancel()
        if value != request { receipt = nil }
        if value.boundaryId != request.boundaryId { target = "" }
        status = nil
        request = value
    }

    func inspect(_ document: MapDocument) async {
        let generation = sequence
        let engine = document.engine
        do {
            let json = try CatalogJSON.encodeText(request)
            let text = try await Task.detached { try engine.catalogAcsDescribe(requestJson: json) }.value
            let result = try CatalogJSON.decode(CatalogACSStatus.self, from: text)
            guard sequence == generation, result.plan.request == request else { return }
            status = result
            if !result.boundaries.contains(where: { $0.layerId == target }) {
                target = result.boundaries.count == 1 ? result.boundaries[0].layerId : ""
            }
        } catch {
            guard sequence == generation else { return }
            self.error = CatalogText.message(error)
        }
    }

    func previewJoin(_ document: MapDocument, example: Bool) async {
        guard !target.isEmpty, let status, status.connected || example, !loading else { return }
        cancel()
        receipt = nil
        let generation = sequence
        let engine = document.engine
        let layer = target
        let control = ServiceDescribeControl()
        self.control = control
        owner = engine.documentLifecycleControl()
        loading = true
        do {
            let json = try CatalogJSON.encodeText(request)
            let text = try await Task.detached {
                try engine.catalogAcsPreview(requestJson: json, layerId: layer, example: example,
                                             authorize: !example, control: control)
            }.value
            let result = try CatalogJSON.decode(CatalogACSPreview.self, from: text)
            guard generation == sequence else { return }
            if result.layerId == target, result.plan.request == request, result.source == (example ? "example" : "api") {
                preview = result
            } else {
                error = "The layer or estimate changed. Preview the current join."
            }
        } catch {
            guard generation == sequence else { return }
            self.error = CatalogText.message(error)
        }
        loading = false
        self.control = nil
    }

    @discardableResult
    func apply(_ document: MapDocument) -> Bool {
        guard let preview, preview.blocked == nil, let owner,
              target == preview.layerId, preview.plan.request == request else { return false }
        let label = preview.source == "example" ? "Apply Simulated Choropleth" : "Apply ACS Choropleth"
        let changed = document.performScopedEngineEdit(label, changesSchema: true, expectedHistory: owner, onError: {
            self.error = CatalogText.message($0)
        }) { engine, admission in
            _ = try engine.catalogAcsApply(admission: admission, reviewId: preview.id)
            return true
        }
        self.owner = nil
        self.preview = nil
        if changed {
            receipt = "\(label) · \(preview.counts.usable) values mapped. Use Undo to remove both the style and the joined fields."
        }
        return changed
    }
}

/// Board 06. The regular Catalog plan and Add action still own boundary
/// acquisition. Only the explicit confirmation sends a Census query.
@MainActor
struct CatalogACSSection: View {
    let model: CatalogSearchModel
    @State private var connecting = false
    @State private var confirming = false
    private var acs: CatalogACSModel { model.acs }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Label("ACS five-year", systemImage: "chart.bar").font(.headline)
                if let status = acs.status {
                    fields(status)
                    Divider()
                    targets(status)
                    if let receipt = acs.receipt {
                        Label(receipt, systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                    }
                    Text(status.plan.notice).font(.callout).fontWeight(.medium)
                } else if acs.error == nil {
                    ProgressView().controlSize(.small)
                }
                if let error = acs.error {
                    Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                    Button("Refresh choices") { model.chooseACS(acs.request) }
                }
            }
            .fixedSize(horizontal: false, vertical: true).padding(14)
        }
        .sheet(isPresented: $connecting) {
            CatalogConnectSheet(providerProfile: "census-acs", destinationHost: "api.census.gov",
                                datasetTitle: "ACS five-year", engine: model.document.engine) {
                model.chooseACS(acs.request)
            }
        }
        .alert("Send this Census request?", isPresented: $confirming) {
            Button("Authorize and Preview Join") {
                Task { await acs.previewJoin(model.document, example: false) }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(acs.status?.plan.disclosure ?? "")
        }
    }

    private func change(_ edit: (inout CatalogACSRequest) -> Void) {
        var next = acs.request
        edit(&next)
        model.chooseACS(next)
    }

    @ViewBuilder private func fields(_ status: CatalogACSStatus) -> some View {
        let plan = status.plan
        Text(plan.credit).font(.callout)
        Picker("Estimate", selection: Binding(get: { acs.request.estimate }, set: { id in
            change { $0.estimate = id; $0.denominator = nil }
        })) {
            ForEach(plan.alternatives, id: \.estimate) { variable in
                Text(variable.label).tag(variable.estimate)
            }
        }
        if acs.request.estimate != "B01003_001E" {
            Picker("Map", selection: Binding(get: { acs.request.denominator != nil }, set: { share in
                change { $0.denominator = share ? "B01001_001E" : nil }
            })) {
                Text("People").tag(false)
                Text("Share of total (%)").tag(true)
            }
        }
        Text(plan.variable.fields).font(.caption.monospaced()).textSelection(.enabled)
        if let base = plan.denominator {
            Text("Denominator · \(base.label)").font(.callout)
            Text(base.fields).font(.caption.monospaced()).textSelection(.enabled)
        }
        Text(plan.uncertainty).font(.callout).foregroundStyle(.secondary)
        Picker("Compare with", selection: Binding(get: { acs.request.comparisonEndYear ?? 0 }, set: { end in
            change { $0.comparisonEndYear = end == 0 ? nil : end }
        })) {
            Text("No other period").tag(0)
            ForEach((2009...2023).reversed(), id: \.self) { end in
                Text("\(String(end - 4))–\(String(end))").tag(end)
            }
        }
        if plan.overlaps {
            Label("Survey periods overlap. Use non-overlapping periods to compare change.", systemImage: "exclamationmark.triangle")
                .font(.callout).foregroundStyle(.orange)
        }
        Picker("2024 boundaries", selection: Binding(get: { acs.request.boundaryId }, set: { id in
            change { $0.boundaryId = id }
        })) {
            ForEach(["county", "state"], id: \.self) { level in
                ForEach(["20m", "5m", "500k"], id: \.self) { scale in
                    let name = level == "county" ? "Counties" : "States"
                    let label = scale == "20m" ? "20M" : (scale == "5m" ? "5M" : "500K")
                    Text("\(name) · 1∶\(label)").tag("census.\(level)-2024-\(scale)")
                }
            }
        }
        Text(plan.key).font(.callout).textSelection(.enabled)
    }

    @ViewBuilder private func targets(_ status: CatalogACSStatus) -> some View {
        if status.boundaries.isEmpty {
            Label("Add the selected boundaries to the map before previewing the join.", systemImage: "map")
                .font(.callout)
        } else {
            Picker("Layer", selection: Binding(get: { acs.target }, set: { acs.select($0) })) {
                Text("Choose layer").tag("")
                ForEach(status.boundaries, id: \.layerId) { layer in
                    Text(layer.choice).tag(layer.layerId)
                }
            }
        }
        if !status.connected {
            Button("Connect Census API key…") { connecting = true }
            Text("Reading definitions is offline. Connect to retrieve estimates.").font(.caption)
        }
        if acs.loading {
            HStack {
                ProgressView().controlSize(.small)
                Text("Preparing join…")
                Button("Stop") { acs.cancel() }
            }
        } else if !acs.target.isEmpty {
            Button("Preview Join…") { confirming = true }
                .buttonStyle(.borderedProminent).disabled(!status.connected)
            if status.plan.level == "county" && acs.request.estimate == "B01003_001E" {
                Button("Try simulated values offline") {
                    Task { await acs.previewJoin(model.document, example: true) }
                }
                Text("Practice with nine Alabama counties and one California county.").font(.caption)
            }
        }
    }
}

@MainActor
struct CatalogACSReviewView: View {
    let model: CatalogSearchModel
    let preview: CatalogACSPreview

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Label("Preview join", systemImage: "tablecells").font(.title2.weight(.semibold))
                if preview.source == "example" {
                    Label("Simulated values · practice only", systemImage: "testtube.2").foregroundStyle(.orange)
                }
                Text("\(preview.plan.variable.label) · \(preview.plan.period)").font(.headline)
                Text("Counts describe whole geographies even when boundaries are clipped.").font(.callout)
                counts
                if !preview.unmatched.isEmpty {
                    Text("Unmatched GEOIDs include \(preview.unmatched.joined(separator: ", ")).")
                        .font(.callout).textSelection(.enabled)
                }
                Divider()
                Text("Matched examples").font(.headline)
                let units = preview.plan.denominator == nil ? "people" : "percent"
                Text("GEOID · estimate in \(units) · 90% margin of error").font(.caption)
                ForEach(preview.examples, id: \.geoid) { item in
                    HStack {
                        Text(item.geoid).font(.body.monospaced())
                        Spacer()
                        if let value = item.mapped {
                            Text(value.formatted(.number.precision(.fractionLength(0...2))))
                            if let margin = item.uncertainty {
                                Text("± \(margin.formatted(.number.precision(.fractionLength(0...2))))")
                            } else {
                                Text(item.estimate.marginAnnotation == "*****" ? "Controlled" : "No margin")
                            }
                        } else {
                            Text(item.status.replacingOccurrences(of: "_", with: " ").capitalized)
                        }
                    }
                    .monospacedDigit()
                }
                if let reason = preview.blocked {
                    Label(reason, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                } else {
                    Divider()
                    Text("Quantiles · \(preview.classes.count) classes").font(.headline)
                    ForEach(preview.classes) { item in
                        HStack {
                            Circle().fill(thematicColor(item.color)).frame(width: 14, height: 14)
                            Text(item.label)
                        }
                    }
                    Text("Unmatched and unavailable values stay unclassified. The table keeps annotations, source and a status field.")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }
            .padding(18).frame(maxWidth: .infinity, alignment: .leading)
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(alignment: .leading, spacing: 0) {
                Divider()
                HStack(spacing: 12) {
                    if let layer = model.acs.status?.boundaries.first(where: { $0.layerId == preview.layerId }) {
                        Text("Layer · \(layer.choice)")
                            .font(.callout).lineLimit(2)
                            .help(layer.choice)
                    }
                    Spacer(minLength: 0)
                    if preview.blocked == nil {
                        Button(preview.source == "api" ? "Apply Choropleth" : "Apply Simulated Choropleth") {
                            model.acs.apply(model.document)
                        }
                        .buttonStyle(.borderedProminent)
                        .fixedSize()
                    }
                }
                .padding(.horizontal, 14).padding(.vertical, 10)
            }
            .background(.regularMaterial)
        }
    }

    private var counts: some View {
        let n = preview.counts
        return Grid(alignment: .leading, horizontalSpacing: 20, verticalSpacing: 6) {
            GridRow { Text("Matched GEOIDs"); Text("\(n.matched)") }
            GridRow { Text("Duplicate keys"); Text("\(n.duplicateBoundaries) map · \(n.duplicateEstimates) table") }
            GridRow { Text("Unmatched"); Text("\(n.unmatchedBoundaries) map · \(n.unmatchedEstimates) table") }
            GridRow { Text("Mappable"); Text("\(n.usable) including \(n.zero) true zeros") }
            GridRow { Text("Unavailable"); Text("\(n.suppressed) suppressed · \(n.missing) missing") }
            GridRow { Text("Zero denominator"); Text("\(n.zeroDenominator)") }
            GridRow { Text("Missing margin"); Text("\(n.unavailableMargin)") }
        }
        .monospacedDigit()
    }
}
