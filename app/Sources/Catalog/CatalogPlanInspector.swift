// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The inspector while the Catalog workspace is shown (board 04, callout 7;
/// CAT-03): the engine's AcquisitionPlan, nothing computed here. Destination
/// and what is sent come from the plan's NetworkDisclosure; credentials are a
/// profile name, never a secret; unknown estimates say why.
@MainActor
struct CatalogPlanInspector: View {
    @Bindable var model: CatalogSearchModel
    /// The dataset whose licence the user is recording (#349): title, host
    /// and the service's advertised terms, captured when the sheet opens,
    /// since recording plans again and replaces the plan.
    @State private var recordingLicence: LicenceTarget?

    struct LicenceTarget: Identifiable {
        let id: String
        let title: String
        let host: String
        let advertised: String?
        let releaseId: String
    }

    var body: some View {
        content
            .sheet(item: $recordingLicence) { target in
                // #349: the user's own entry clears the licence blocker
                // (catalog.service_licence.set is host-only).
                CatalogServiceLicenceSheet(datasetTitle: target.title, destinationHost: target.host,
                                           releaseId: target.releaseId,
                                           advertised: target.advertised,
                                           offersStorage: target.id.hasPrefix("wms.") || target.id.hasPrefix("wmts."),
                                           offersRangeStorage: CatalogStac.isStac(target.id)) {
                    name, attribution, url, permitsStorage, publication in
                    await model.recordServiceLicence(name: name, attribution: attribution, url: url,
                                                     permitsStorage: permitsStorage, publication: publication,
                                                     expectedDataset: target.id)
                }
            }
    }

    @ViewBuilder private var content: some View {
        if model.collection == .projectFolder {
            ContentUnavailableView("Local Inspection", systemImage: "folder",
                description: Text("Review the selected source before adding data. No provider request is required."))
        } else if model.collection == .placeNames {
            Form {
                Section("Catalog Search Area") {
                    LabeledContent("Current area", value: model.areaKind.title)
                    if let hit = model.places.selected, case let .place(name, _, bounds) = hit.reviewArea {
                        LabeledContent("Proposed area", value: name)
                        Text(CatalogText.bounds(bounds))
                            .font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                        Text("Choose Use Area for Catalog Search to apply these bounds. Saving a label leaves the area unchanged.")
                            .font(.callout)
                    } else {
                        Text("Choose a place to preview its search bounds.").foregroundStyle(.secondary)
                    }
                }
            }.formStyle(.grouped)
        } else if let plan = model.plan, let review = plan.opentopography {
            CatalogOpenTopographyInspector(plan: plan, review: review)
        } else if let plan = model.plan {
            CatalogPlanForm(plan: plan, layerName: $model.layerName,
                            layerNames: Dictionary(model.document.state.layers.map { ($0.id, $0.name) },
                                                   uniquingKeysWith: { first, _ in first }),
                            imageryLayer: model.descriptor?.service?.ogcImagery, ogcImagery: $model.ogcImagery,
                            attributionRequired: model.descriptor?.attributionRequired,
                            isRaster: CatalogAreaChoices.isRaster(model.descriptor), isPlanning: model.isPlanning,
                            recordLicence: model.canRecordServiceLicence ? {
                                recordingLicence = LicenceTarget(id: plan.datasetId, title: plan.title,
                                                                 host: plan.destination.destinationHost,
                                                                 advertised: model.descriptor?.licence.note,
                                                                 releaseId: plan.release.id)
                            } : nil,
                            imagery: CatalogStac.isStac(plan.datasetId) ? model : nil,
                            overture: plan.providerId == "overture" ? model : nil)
        } else if let error = model.planError {
            ContentUnavailableView {
                Label("No Plan for This Area", systemImage: "exclamationmark.triangle")
            } description: { Text(error) } actions: {
                if !model.ogcImagery.isEmpty {
                    Button("Reset Imagery Options") { model.ogcImagery = .init() }
                }
            }
        } else if model.selectedDatasetId != nil {
            ProgressView("Planning…").controlSize(.small).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ContentUnavailableView("No Dataset", systemImage: "books.vertical",
                                   description: Text("Choose a dataset to see what adding it would send, cost and require."))
        }
    }
}

/// The plan's sections; separate from the model so it renders from a fixture.
@MainActor
struct CatalogPlanForm: View {
    let plan: CatalogAcquisitionPlan
    @Binding var layerName: String?
    /// Layer names by id, so a corridor reads "Buffer of “rivers” …" (#778).
    var layerNames: [String: String] = [:]
    /// A WMS/WMTS layer's offer and the options asked of it (#348).
    var imageryLayer: CatalogOgcImageryLayer? = nil
    var ogcImagery: Binding<CatalogOgcImageryRequest> = .constant(CatalogOgcImageryRequest())
    /// The descriptor's `attribution_required`; the plan's attribution text
    /// decides when the descriptor is not loaded.
    var attributionRequired: Bool?
    /// The descriptor is a raster: cropped to the area's envelope, with no
    /// area rule (#778).
    var isRaster = false
    var isPlanning = false
    /// A connected service's dataset blocked by its licence (#349): the
    /// Usage section offers Record Licence…, which calls this.
    var recordLicence: (() -> Void)? = nil
    /// A STAC dataset's model (#347): the Imagery section edits its choices.
    var imagery: CatalogSearchModel? = nil
    var overture: CatalogSearchModel? = nil
    /// The inspector can disappear before Return. A keystroke edits only
    /// the plan inputs and invalidates the old Add authorization immediately.
    var nameInput: Binding<String> {
        Binding(get: { layerName ?? "" }, set: { layerName = $0.isEmpty ? nil : $0 })
    }

    var body: some View {
        Form {
            Section("Acquisition Plan") {
                if isPlanning { Label("Updating plan…", systemImage: "clock").font(.caption) }
                LabeledContent("Source", value: plan.title)
                LabeledContent("Release", value: CatalogText.release(plan.release))
                LabeledContent("Area", value: plan.area.kind.title)
                if let detail = Self.areaDetail(plan, layerNames: layerNames) {
                    Text(detail).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                }
                Text(CatalogText.area(plan.area))
                    .font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                Text("Frozen at revision \(plan.area.frozenAtRevision); panning later does not change it.")
                    .font(.caption).foregroundStyle(.secondary)
                if let zoom = plan.zoom {
                    LabeledContent("Zoom", value: "z\(zoom)")
                }
                if let detail = plan.requestedDetail {
                    LabeledContent("Requested", value: detail)
                }
                LabeledContent("Result", value: Self.result(plan, isRaster: isRaster))
                if let rule = Self.areaRuleRow(plan, isRaster: isRaster) { LabeledContent("Area rule", value: rule) }
                LabeledContent("New layer") {
                    TextField("New layer", text: nameInput, prompt: Text(plan.layerName))
                        .labelsHidden().multilineTextAlignment(.trailing)
                }
            }
            if let imageryLayer { CatalogImageryOptionsView(layer: imageryLayer, plan: plan.ogcImagery, request: ogcImagery) }
            if let imagery {
                CatalogImagerySection(model: imagery)
            }
            if let overture, let descriptor = overture.descriptor, descriptor.id == plan.datasetId {
                CatalogOvertureFields(model: overture, descriptor: descriptor, plan: plan)
            }
            Section(plan.providerId == "osm-local" ? "Local import" : "Network") {
                ForEach(Self.networkRows(plan), id: \.title) { LabeledContent($0.title, value: $0.value) }
                if let scope = plan.connectionScope {
                    LabeledContent("Account", value: scope.profileId)
                    LabeledContent("Purpose", value: scope.intendedUse == "acquire_snapshot" ? "Acquire snapshot" : "Review required")
                    if scope.cost == "aws_requester_pays" {
                        LabeledContent("Charges", value: "AWS Requester Pays")
                        Text("Add asks for your approval each time. AWS charges for requests and transfer, including work before Stop.")
                            .font(.caption).foregroundStyle(.secondary)
                    } else {
                        LabeledContent("Charges", value: scope.cost == "no_charge" ? "None authorized" : "Review required")
                    }
                }
                Label(Self.networkNote(plan), systemImage: "info.circle")
                    .font(.caption).foregroundStyle(.secondary)
            }
            Section("Estimates") {
                ForEach(Self.estimateRows(plan), id: \.title) { LabeledContent($0.title, value: $0.value) }
            }
            if let budget = plan.transfer?.checkpointBudget {
                Section("Transfer limits") {
                    LabeledContent("Requests", value: CatalogText.count(budget.requests))
                    LabeledContent("Download", value: CatalogText.bytes(budget.bodyBytes))
                    LabeledContent("Metadata", value: CatalogText.bytes(budget.metadataBytes))
                    LabeledContent("Largest response", value: CatalogText.bytes(budget.bufferBytes))
                    LabeledContent("Temporary data", value: CatalogText.bytes(budget.scratchBytes))
                    if budget.approvedChargeCents == 0 {
                        Text("No charges authorized. Final disk use is unknown until the working copy is written.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    if plan.transfer?.unit == "service_page" {
                        Text("Pages can change during a break. After Stop, review the plan and choose Start Over to read from the first page.")
                            .font(.caption).foregroundStyle(.secondary)
                    } else {
                        Text("Stop saves verified ranges when the server confirms a version and size. Resume rechecks each source. Older transfers can expire.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
            } else if plan.transfer != nil {
                Section("Transfer") {
                    if let limit = plan.transfer?.maxDownloadBytes {
                        LabeledContent("Download limit", value: CatalogText.bytes(limit))
                    }
                    Text("Saved ranges are unavailable for this plan. After Stop, Add starts a new download.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            Section("Usage") {
                CatalogLicenceBadge(plan.licence)
                LabeledContent("Attribution", value: (attributionRequired ?? (plan.attribution != nil)) ? "Required on the map" : "Not required")
                if let attribution = plan.attribution {
                    Text(attribution).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                }
                if let rights = plan.rights {
                    // Form flattens the rows in this section. Keep the six
                    // fixed right names distinct from numeric blocker offsets.
                    ForEach(rights.rows, id: \.0) { row in
                        LabeledContent(row.0, value: row.1)
                    }
                    if let notice = rights.notice {
                        Text(notice).font(.caption).foregroundStyle(.secondary)
                    }
                }
                if plan.providerId == "hydrosheds", let note = plan.licence.note {
                    Label(note, systemImage: "doc.text")
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let checked = plan.licence.checkedOn {
                    LabeledContent("Terms reviewed", value: CatalogText.date(checked))
                }
                if let terms = plan.licence.url {
                    Text(terms).font(.caption).textSelection(.enabled)
                }
                ForEach(plan.licence.restrictions, id: \.self) { restriction in
                    Text(restriction).font(.caption).foregroundStyle(.secondary)
                }
                ForEach(Array(plan.blockers.enumerated()), id: \.offset) { _, blocker in
                    Label(blocker.reason, systemImage: "exclamationmark.triangle")
                        .font(.caption).foregroundStyle(.orange)
                }
                if let recordLicence {
                    Button("Record Licence…", action: recordLicence)
                        .accessibilityHint("Enter the licence you read in the service's terms; only you can clear this blocker")
                }
            }
        }
        .formStyle(.grouped)
    }

    /// Board 04's "Buffer of …" under the area's title (#778).
    static func areaDetail(_ plan: CatalogAcquisitionPlan, layerNames: [String: String] = [:]) -> String? {
        CatalogAreaChoices.detail(plan.area.kind) { layerNames[$0] }
    }

    /// `Intersect · whole features` or `Clip · features cut to the area`,
    /// only with Clip to area and only for features (#778): a raster is
    /// cropped to the area's envelope and has no area rule.
    static func areaRuleRow(_ plan: CatalogAcquisitionPlan, isRaster: Bool = false) -> String? {
        guard plan.clip, plan.result == "clipped_working_copy", !isRaster else { return nil }
        return (plan.areaRule ?? .intersect) == .clip ? "Clip · features cut to the area"
            : "Intersect · features meeting the area, kept whole"
    }

    static func networkRows(_ plan: CatalogAcquisitionPlan) -> [(title: String, value: String)] {
        let destination = plan.usesBundledSolent ? "On this Mac · Solent sample" : plan.destination.destinationHost
        var rows = [("Destination", destination), ("Sends", plan.destination.sends),
                    ("Credentials", CatalogText.credential(plan.credential))]
        // #56: the place was looked up before this plan; say what went where.
        if case .place(_, "apple_maps", _) = plan.area.kind {
            rows.append(("Place lookup", placeLookup))
        } else if case .place(_, let provider, _) = plan.area.kind, ["gnis", "geonames"].contains(provider) {
            rows.append(("Place lookup", "Offline · approximate point window. No name was sent."))
        }
        return rows
    }

    static let placeLookup = "Apple Maps · the name you typed was sent when you searched; acquiring sends nothing to Apple"

    static func networkNote(_ plan: CatalogAcquisitionPlan) -> String {
        if plan.providerId == "osm-local" { return "Importing these snapshots makes no network requests." }
        if plan.usesBundledSolent { return "Adding this sample makes no network requests." }
        return plan.destination.canRevealArea
            ? "The files requested can reveal the approximate area. No project data or prompts are sent, and the on-device assistant is not involved."
            : "The requests do not depend on your area. No project data or prompts are sent, and the on-device assistant is not involved."
    }

    static func estimateRows(_ plan: CatalogAcquisitionPlan) -> [(title: String, value: String)] {
        var rows: [(title: String, value: String)] = []
        // A tiled source (#353, #352) counts tiles first: board 14's "1 tile".
        if let tiles = plan.estimates.tiles { rows.append(("Tiles", CatalogText.tiles(tiles))) }
        rows += [("Features", CatalogText.features(plan.estimates.features)),
                 ("Download", CatalogText.estimate(plan.estimates.downloadBytes, unit: CatalogText.bytes)),
                 ("Project disk", CatalogText.estimate(plan.estimates.diskBytes, unit: CatalogText.bytes)),
                 ("Requests", CatalogText.estimate(plan.estimates.requests))]
        // #778: the requested area's size, from the frozen area.
        if let area = plan.estimates.areaKm2 { rows.append(("Requested area", CatalogAreaChoices.area(area))) }
        return rows
    }

    /// Every line the form shows, for tests and #362's summaries.
    /// The Result row: a raster's crop is never called intersecting or
    /// clipped features (#778).
    static func result(_ plan: CatalogAcquisitionPlan, isRaster: Bool) -> String {
        CatalogText.result(plan.result, clip: plan.clip, rule: plan.areaRule ?? .intersect, raster: isRaster)
    }

    static func lines(_ plan: CatalogAcquisitionPlan, attributionRequired: Bool?, isRaster: Bool = false) -> [String] {
        var out = ["Source: \(plan.title)", "Release: \(CatalogText.release(plan.release))",
                   "Area: \(plan.area.kind.title)"]
        if let detail = areaDetail(plan) { out.append(detail) }
        out.append(CatalogText.area(plan.area))
        if let zoom = plan.zoom { out.append("Zoom: z\(zoom)") }
        if let detail = plan.requestedDetail { out.append("Requested: \(detail)") }
        out.append("Result: \(result(plan, isRaster: isRaster))")
        if let rule = areaRuleRow(plan, isRaster: isRaster) { out.append("Area rule: \(rule)") }
        out.append("New layer: \(plan.layerName)")
        out += networkRows(plan).map { "\($0.title): \($0.value)" } + [networkNote(plan)]
        out += estimateRows(plan).map { "\($0.title): \($0.value)" }
        out.append(CatalogText.licence(plan.licence))
        out.append("Attribution: " + ((attributionRequired ?? (plan.attribution != nil)) ? "Required on the map" : "Not required"))
        out += plan.licence.restrictions + plan.blockers.map(\.reason)
        return out
    }
}
