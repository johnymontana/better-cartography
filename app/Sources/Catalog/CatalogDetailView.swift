// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI

/// The selected dataset: facts (and elevation facts, board 14), schema,
/// bundled sample rows, attribution with Copy and the exact source location,
/// the coverage preview over the project map and the Area/Clip/Add bar.
@MainActor
struct CatalogDetailView: View {
    @Bindable var model: CatalogSearchModel
    let preview: CatalogCoveragePreviewModel
    let inventory: StudioProductInventory
    let onEdit: () -> Void

    var body: some View {
        if let d = model.descriptor {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    if model.transferPlanChanged {
                        Label("The plan changed. Check the area and source before starting a new transfer. Saved ranges belong to the original plan.",
                              systemImage: "exclamationmark.triangle")
                            .font(.callout)
                    }
                    if let transfer = model.displayedTransfer,
                       let record = transfer.record {
                        CatalogJobCard(model: model.document.catalogJobs,
                                       stages: transfer.plan.stages.map(\.rawValue), datasetId: d.id, transferRecord: record)
                            .background(.regularMaterial, in: .rect(cornerRadius: 10))
                    }
                    if d.providerId == CatalogFirmsReport.provider {
                        CatalogFirmsSection(engine: model.document.engine, dataset: d.id,
                                            select: { model.reviewAlternative($0) }).id(d.id)
                    }
                    if d.providerId == "naip" {
                        CatalogAerialReview(model: model, datasetID: d.id)
                    }
                    if let boundary = d.boundary {
                        CatalogBoundaryControls(model: model, edition: boundary)
                    }
                    if let plan = model.plan, plan.datasetId == d.id, let review = plan.water {
                        CatalogWaterSection(model: model, plan: plan, review: review).id(plan.planId)
                    }
                    if d.providerId == "worldcover" {
                        CatalogLandCoverLegend(engine: model.document.engine, datasetID: d.id) {
                            model.reviewAlternative($0)
                        }.id(d.id)
                    }
                    if let review = model.plan?.opentopography, model.plan?.datasetId == d.id {
                        CatalogOpenTopographyCard(review: review) { model.reviewDirectUSGS() }
                    }
                    if let edition = d.naturalEarth {
                        CatalogNaturalEarthView(model: model, edition: edition)
                    }
                    if let choice = CatalogGebco(id: d.id) {
                        CatalogGebcoOptions(model: model, choice: choice, descriptor: d)
                    }
                    if CatalogTerrainOptions.includes(d.id) {
                        CatalogTerrainReview(model: model)
                    }
                    if d.providerId == "osm" || d.providerId == "osm-local" {
                        // Keep the regional footprint and consent together with the reviewed area.
                        CatalogOSMSection(model: model, descriptor: d).id(model.plan?.planId ?? d.id)
                    }
                    if d.providerId != "osm-local" {
                        CatalogRegistrySection(engine: model.document.engine, datasetID: d.id, onChange: model.replan).id(d.id)
                    }
                    if d.id == CatalogSwissSurvey.dataset {
                        CatalogSwissReview(model: model)
                    } else if d.id == CatalogSurveyChoice.dataset {
                        CatalogSurveySection(model: model, descriptor: d)
                    } else if d.id == CatalogSeamlessTile.dataset {
                        CatalogSeamlessSection(model: model, descriptor: d)
                    }
                    CatalogDescriptorFacts(descriptor: d, plan: model.isPlanning ? nil : model.plan,
                                           cachedOn: model.plan?.cachedOn ?? model.page?.cachedOn,
                                           preview: preview, areaKind: model.areaKind,
                                           planError: model.isPlanning ? nil : model.planError)
                    VStack(alignment: .leading, spacing: 6) {
                        StudioHeading("Already in this map")
                        StudioProductCoverage(inventory: inventory, dataset: d.id).font(.callout)
                    }
                    if d.providerId != "osm-local" {
                        CatalogSaveSources(document: model.document, ids: [d.id], endpoint: d.service).id(d.id)
                    }
                    // A STAC dataset searches for scenes only on request.
                    if let reason = d.unavailable, model.plan?.opentopography == nil {
                        CatalogUnavailableNote(reason: reason)
                    } else if CatalogStac.isStac(d.id) {
                        CatalogStacScenePicker(model: model)
                    }
                    if d.id == CatalogLookoutInventory.datasetID {
                        CatalogLookoutInventorySection(engine: model.document.engine, onEdit: onEdit)
                    }
                    // #354: USGS 3DEP finds its files in The National Map.
                    if d.providerId == "usgs", d.pinnedAssets.isEmpty || d.release.id.hasPrefix("tnm-"),
                       d.id != CatalogSurveyChoice.dataset, d.id != CatalogSeamlessTile.dataset {
                        CatalogElevationProductsSection(model: model, descriptor: d, client: model.document.engine)
                    }
                }
                .padding(20)
            }
            .safeAreaInset(edge: .bottom) { CatalogActionBar(model: model) }
            .task { await CatalogConnections.shared.primeOnce(engine: model.document.engine) }
        } else if let error = model.describeError {
            ContentUnavailableView {
                Label("Dataset Unavailable", systemImage: "exclamationmark.triangle")
            } description: { Text(error) } actions: {
                Button("Retry Details") { model.select(model.selectedDatasetId) }
            }
        } else if model.selectedDatasetId != nil {
            ProgressView().controlSize(.small).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ContentUnavailableView("Choose a Dataset", systemImage: "books.vertical",
                                   description: Text("Search the cached descriptors, or browse collections in the sidebar."))
        }
    }
}

/// The descriptor's content, separate from the model so it renders from a
/// fixture in tests.
@MainActor
struct CatalogDescriptorFacts: View {
    let descriptor: CatalogDatasetDescriptor
    let plan: CatalogAcquisitionPlan?
    let cachedOn: String?
    let preview: CatalogCoveragePreviewModel?
    let areaKind: CatalogAreaKind
    var planError: String? = nil
    @State private var copied = false

    var body: some View {
        let d = descriptor
        VStack(alignment: .leading, spacing: 18) {
            HStack(alignment: .top, spacing: 12) {
                CatalogDatasetIcon(geometry: d.geometry, size: 44)
                VStack(alignment: .leading, spacing: 3) {
                    Text(d.title).font(.title2.weight(.semibold))
                    Text("\(d.providerName) · \(d.id)").font(.callout).foregroundStyle(.secondary)
                }
                Spacer()
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text("\(d.title), \(d.providerName), \(d.id)"))
            .accessibilityAddTraits(.isHeader)

            let source = Self.sourceFacts(d)
            VStack(alignment: .leading, spacing: 10) {
                Text("Source specifications").font(.headline).accessibilityAddTraits(.isHeader)
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 165), spacing: 14, alignment: .topLeading)],
                          alignment: .leading, spacing: 10) {
                    ForEach(source.indices, id: \.self) { index in
                        fact(source[index].title, source[index].value)
                    }
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Licence").font(.caption).foregroundStyle(.secondary)
                        CatalogLicenceBadge(d.licence)
                    }
                    fact("Checked", cachedOn.map { "Descriptor cached \(CatalogText.date($0))" } ?? "Descriptor cached · date unknown")
                }
            }
            Divider()
            VStack(alignment: .leading, spacing: 10) {
                Text("Area and estimates").font(.headline).accessibilityAddTraits(.isHeader)
                if let preview {
                    CatalogCoveragePreview(model: preview, areaKind: areaKind,
                                           outline: plan.flatMap { CatalogAreaChoices.outline(of: $0, for: areaKind) })
                }
                Text("The outline shows your request. Actual coverage depends on the source.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                if let planError {
                    Label(planError, systemImage: "exclamationmark.triangle")
                        .font(.callout).fixedSize(horizontal: false, vertical: true)
                } else {
                    ForEach(Self.estimates(plan), id: \.title) { item in
                        fact(item.title, item.value)
                    }
                }
                if !d.estimateBasis.isEmpty {
                    Text(d.estimateBasis).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                }
            }
            Divider()
            Text(d.summary).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)

            if !d.columns.isEmpty {
                DisclosureGroup("Schema · \(d.columns.count) fields") {
                    Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 5) {
                        ForEach(Array(d.columns.enumerated()), id: \.offset) { _, c in
                            GridRow {
                                Text(c.name).font(.callout.monospaced()).textSelection(.enabled)
                                Text(c.dataType).font(.caption.monospaced()).foregroundStyle(.secondary)
                            }
                            .help(c.doc ?? "")
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading).padding(4)
                }
            }

            if !d.sampleRows.isEmpty {
                let keys = Self.sampleKeys(d)
                GroupBox {
                    ScrollView(.horizontal) {
                        Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 5) {
                            GridRow {
                                ForEach(keys, id: \.self) { Text($0).font(.caption.monospaced()).foregroundStyle(.secondary) }
                            }
                            ForEach(Array(d.sampleRows.enumerated()), id: \.offset) { _, row in
                                GridRow {
                                    ForEach(keys, id: \.self) { key in
                                        Text(Self.cell(row[key])).font(.callout).lineLimit(1)
                                    }
                                }
                            }
                        }
                        .padding(4)
                    }
                } label: {
                    Label(Self.sampleTitle(d), systemImage: "list.bullet.rectangle")
                }
            }

            GroupBox {
                VStack(alignment: .leading, spacing: 8) {
                    Text(d.licence.attribution ?? "No attribution text in the descriptor")
                        .font(.callout).textSelection(.enabled)
                    Text("Source location · \(d.sourceLocation)")
                        .font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                    HStack {
                        Button(copied ? "Copied" : "Copy Attribution") {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(d.licence.attribution ?? "", forType: .string)
                            copied = true
                        }
                        .controlSize(.small)
                        .disabled(d.licence.attribution == nil)
                        if d.attributionRequired {
                            Text("Required on the map").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(4)
            } label: { Label("Attribution & Location", systemImage: "c.circle") }
        }
        .onChange(of: descriptor.id) { copied = false }
    }

    private func fact(_ title: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            Text(value).font(.callout).fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(title))
        .accessibilityValue(Text(value))
    }

    /// The fact grid, in reading order (board 04 callout 6, board 14).
    static func facts(_ d: CatalogDatasetDescriptor, plan: CatalogAcquisitionPlan?, cachedOn: String?)
        -> [(title: String, value: String)] {
        sourceFacts(d) + estimates(plan)
    }

    private static func sourceFacts(_ d: CatalogDatasetDescriptor)
        -> [(title: String, value: String)] {
        var facts: [(title: String, value: String)] = [
            ("Geometry", d.geometry.title), ("Coverage", CatalogText.coverage(d.coverage)),
            ("Release", CatalogText.release(d.release)), ("Detail", d.detail ?? "Unknown · not in the descriptor"),
        ]
        if let xyz = d.xyz, let row = CatalogText.resolutionByZoom(xyz) {
            facts.append(("Resolution by zoom", row))
        }
        if let e = d.elevation {
            facts += [
                ("Surface", CatalogGebco(id: d.id).map { $0.subIce ? "Sub-ice" : "Ice surface" } ?? CatalogText.surface(e.surface)), ("Vertical", "\(e.verticalUnit) · \(e.verticalReference)"),
                ("Native resolution", d.providerId == "gebco" ? "15 arc-seconds" : e.nativeResolutionM.map { "\(CatalogText.degrees($0)) m" } ?? "Unknown · not in the descriptor"),
                ("Nodata", e.nodata ?? "None declared"),
            ]
        }
        return facts
    }

    private static func estimates(_ plan: CatalogAcquisitionPlan?) -> [(title: String, value: String)] {
        [
            ("In your area", plan.map { CatalogText.inArea($0.estimates) } ?? "Planning…"),
            ("Download", plan.map { CatalogText.estimate($0.estimates.downloadBytes, unit: CatalogText.bytes) } ?? "Planning…"),
        ]
    }

    static func sampleTitle(_ d: CatalogDatasetDescriptor) -> String {
        "Sample Rows · shipped with the descriptor (\(d.release.id))"
    }

    /// Column order: the schema's columns first, then any other keys.
    static func sampleKeys(_ d: CatalogDatasetDescriptor) -> [String] {
        let present = Set(d.sampleRows.flatMap(\.keys))
        let ordered = d.columns.map(\.name).filter(present.contains)
        return ordered + present.subtracting(ordered).sorted()
    }

    static func cell(_ value: JSONValue?) -> String {
        switch value {
        case nil, .null?: "—"
        case .string(let s)?: s
        case .bool(let b)?: b ? "true" : "false"
        case .integer(let i)?: String(i)
        case .number(let n)?: n.formatted()
        case let other?: other.jsonText
        }
    }
}

/// The Area picker's items, shared by the action bar and the area chip: map
/// extent, current view, the chosen place (when there is one) and Place…,
/// which opens the place search (#56).
enum CatalogAreaPicker {
    static let findPlace = "find_place"
    static let offlinePlace = "offline_place"

    @MainActor @ViewBuilder
    static func items(_ kind: CatalogAreaKind, polygonHelp: String? = nil) -> some View {
        Text(CatalogAreaKind.mapExtent.title).tag("map_extent")
        Text("Current view").tag("current_view")
        if case .place = kind { Text(kind.title).tag("place") }
        Text("Place names on this Mac…").tag(offlinePlace)
        Text("Place via Apple Maps…").tag(findPlace)
        choiceItems(kind, polygonHelp: polygonHelp)
    }
}

/// Area, Clip and Add to Map: the bottom bar of the detail view.
@MainActor
struct CatalogActionBar: View {
    @Bindable var model: CatalogSearchModel
    @State private var transfer: CatalogTransferStatus?
    @State private var transferError: String?

    // An attempt owned by another process can change while a confirmation
    // is open. A synchronously refused action emits no local job event.
    @State private var refresh = 0
    private struct StatusRequest: Equatable {
        let jobs: CatalogJobModel.TransferKey
        let refresh: Int
    }

    private var transferKey: StatusRequest {
        StatusRequest(jobs: model.document.catalogJobs.transferKey(for: model.plan?.planId), refresh: refresh)
    }

    private var current: CatalogTransferStatus? {
        guard transfer?.planId == model.plan?.planId else { return nil }
        return transfer
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let notice = model.visibleHits.first(where: { $0.datasetId == model.selectedDatasetId })?.retiredEditionNotice {
                Label(notice, systemImage: "clock.arrow.circlepath").font(.caption)
            }
            if !model.isPlanning, !model.reviewingOlderAttempt(current),
               let attempt = current?.attempt, attempt.state != "committed",
               model.document.catalogJobs.live == nil || model.document.catalogJobs.live?.id == attempt.jobId {
                let usage = attempt.usage
                CatalogTransferMeasurements(usage: usage, providerId: model.plan?.providerId)
                if attempt.state == "paused" {
                    if model.plan?.transfer?.unit == "service_page" {
                        Text("Pages may have changed. Start Over reads the service from the first page.")
                            .font(.caption).foregroundStyle(.secondary)
                    } else if usage.checkpointBytes == 0 {
                        Text("No verified ranges were saved. Choose Start Over to try again.")
                            .font(.caption).foregroundStyle(.secondary)
                    } else if current?.canResume == true {
                        Text("\(CatalogText.bytes(usage.checkpointBytes)) saved locally. Resume checks the source and every saved range before adding the layer.")
                            .font(.caption).foregroundStyle(.secondary)
                    } else if current?.restartJob(for: model.plan?.planId) != nil {
                        Text("Resume is unavailable for this attempt. Review the plan before starting over.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
                if let until = attempt.retryAfterUnix, Double(until) > Date.now.timeIntervalSince1970 {
                    Text("Provider busy. Try again after \(Date(timeIntervalSince1970: Double(until)).formatted()).")
                        .font(.caption)
                }
            }
            if let transferError { Text(transferError).font(.caption).foregroundStyle(.secondary) }
            if model.isPlanning {
                Label("Updating plan…", systemImage: "clock").font(.caption).foregroundStyle(.secondary)
            } else if model.planError != nil {
                Button("Retry Plan") { model.replan() }
            } else if let reason = model.addError ?? model.addDisabledReason {
                Text(reason).font(.caption).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if model.plan?.transfer?.checkpointBudget != nil,
               transferError != nil || model.addError != nil || current?.attempt?.state == "publishing" {
                Button("Refresh Transfer Status") { refresh &+= 1 }
                    .controlSize(.small)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) { areaPicker; clipControls; Spacer(); addButton }
                // The area menu can be as wide as its longest choice. Moving
                // only Add to another row still clipped the rule picker next
                // to the inspector, even in a 1440 pt window.
                VStack(alignment: .leading, spacing: 8) {
                    areaPicker
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 12) { clipControls; Spacer(); addButton }
                        VStack(alignment: .leading, spacing: 8) {
                            HStack(spacing: 12) { clipControls }
                            HStack(spacing: 12) { addButton }
                        }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 20).padding(.vertical, 12)
        .background(.bar)
        .onChange(of: model.plan?.planId) { payerReview = nil; confirmingRestart = nil }
        .confirmationDialog("Approve AWS charges for this Add?", isPresented: Binding(
            get: { payerReview != nil }, set: { if !$0 { payerReview = nil } }
        ), presenting: payerReview) { reviewed in
            Button("Approve Charges and Add", role: .destructive) {
                if model.add(approvedPlan: reviewed) == nil { refresh &+= 1 }
            }
            Button("Cancel", role: .cancel) {}
        } message: { reviewed in
            if let scope = reviewed.connectionScope {
                let scenes = reviewed.serviceOptions?.imagery?.scenes.joined(separator: ", ") ?? reviewed.requestedDetail ?? ""
                Text("Payer profile · \(scope.profileId)\n\(scope.destinationHost)\n\(reviewed.title) · \(CatalogText.area(reviewed.area))\n\(scenes)\nAWS Requester Pays bills S3 requests and transfer at your account rates. Up to 4,096 requests and 256 MiB of payload. Stopping cannot undo charges already incurred.")
            }
        }
        .task(id: transferKey) {
            transfer = nil
            transferError = nil
            guard let plan = model.plan, plan.transfer?.checkpointBudget != nil else { return }
            let engine = model.document.engine
            do {
                let id = plan.planId
                while !Task.isCancelled {
                    let text = try await Task.detached(priority: .utility) {
                        try engine.catalogTransferStatus(planId: id)
                    }.value
                    guard !Task.isCancelled, model.plan?.planId == id else { return }
                    let status = try CatalogJSON.decode(CatalogTransferStatus.self, from: text)
                    transfer = status
                    if model.document.catalogJobs.live != nil {
                        try await Task.sleep(for: .seconds(1))
                        continue
                    }
                    // Another process may still own this plan.
                    if status.attempt?.state == "running" {
                        try await Task.sleep(for: .seconds(3))
                        continue
                    }
                    guard let until = status.attempt?.retryAfterUnix else { break }
                    let delay = Double(until) - Date.now.timeIntervalSince1970
                    guard delay > 0 else { break }
                    try await Task.sleep(for: .seconds(min(delay + 1, 3600)))
                }
            } catch {
                if !Task.isCancelled { transferError = CatalogText.message(error) }
            }
        }
    }

    private var areaPicker: some View {
        Picker("Area", selection: Binding(get: { model.areaKind.name }, set: { name in
            if CatalogAreaPicker.choose(name, model: model, choosing: $choosingArea) { return }
            switch name {
            case "current_view": model.chooseCurrentView()
            case CatalogAreaPicker.offlinePlace: model.browse(.placeNames)
            case CatalogAreaPicker.findPlace: findingPlace = true
            case "place": break
            default: model.chooseArea(.mapExtent)
            }
        })) {
            CatalogAreaPicker.items(model.areaKind, polygonHelp: model.areaFeatureHelp(polygon: true))
        }
        .frame(minWidth: 122, idealWidth: 166, maxWidth: 208)
        .help("Map extent follows the document; Current view is a snapshot of what the map shows now; Choose local place names or submit a name to Apple Maps.")
        .popover(isPresented: $findingPlace, arrowEdge: .top) {
            PlaceSearchPopover { candidate in model.choosePlace(candidate); findingPlace = false }
        }
        .catalogAreaChoicePopovers(model: model, choosing: $choosingArea)
    }

    @ViewBuilder private var clipControls: some View {
        Toggle("Clip to area", isOn: $model.clip)
            .fixedSize()
        if let id = model.selectedDatasetId, CatalogWater.isContext(id) {
            Text("Cut to study area").font(.caption)
        } else if !CatalogAreaChoices.isRaster(model.descriptor) {
            CatalogAreaRulePicker(model: model)
        }
    }

    @ViewBuilder private var addButton: some View {
        if model.reviewingOlderAttempt(current) {
            Text("A newer attempt owns this plan. Review the latest transfer in Activity.")
                .font(.caption).fixedSize(horizontal: false, vertical: true)
        } else if let profile = connectProfile {
            // #338: a dataset needing a key no profile provides gets
            // Connect… in place of Add to Map (board 15).
            Button { connecting = true } label: { Label("Connect…", systemImage: "key.fill") }
                .buttonStyle(.borderedProminent).controlSize(.large)
                .accessibilityHint("Saves an API key for \(profile) in your Keychain, then plans again")
                .sheet(isPresented: $connecting) {
                    CatalogConnectSheet(providerProfile: profile,
                                        destinationHost: model.plan?.destination.destinationHost ?? "the provider",
                                        datasetTitle: model.plan?.title, engine: model.document.engine,
                                        onConnected: { model.replan() })
                }
        } else if let current, let attempt = current.attempt, attempt.state == "paused" {
            if attempt.usage.checkpointBytes > 0 {
                Button {
                    if model.resume(current) == nil { refresh &+= 1 }
                } label: { Label("Resume", systemImage: "play.fill") }
                    .buttonStyle(.borderedProminent).controlSize(.large)
                    .disabled(!current.canResume || !model.canAdd || model.document.catalogJobs.live != nil)
                    .accessibilityHint("Checks the source and reuses verified ranges for this plan")
            }
            Button("Start Over…") { confirmingRestart = attempt.jobId }
                .disabled(current.restartJob(for: model.plan?.planId) == nil || !model.canAdd || model.document.catalogJobs.live != nil)
                .confirmationDialog("Start the download again?", isPresented: Binding(
                    get: { confirmingRestart == attempt.jobId }, set: { if !$0 { confirmingRestart = nil } }
                )) {
                    Button("Start Over", role: .destructive) {
                        if model.restart(current) == nil { refresh &+= 1 }
                    }
                } message: {
                    Text("This discards any saved ranges and starts a new transfer. The provider may charge again.")
                }
        } else if current?.attempt?.state == "publishing" {
            Text(model.document.catalogJobs.live?.id == current?.attempt?.jobId
                 ? "Adding the layer…" : "The last transfer may have added a layer. Check the map first. To review a different plan, change New layer in the inspector.")
                .font(.caption).fixedSize(horizontal: false, vertical: true)
        } else if current?.attempt?.state == "running" {
            Text(model.document.catalogJobs.live?.id == current?.attempt?.jobId
                 ? "Transfer in progress" : "Another transfer is using this plan.").font(.caption)
        } else {
            Button {
                if let plan = model.plan, plan.connectionScope?.cost == "aws_requester_pays" {
                    payerReview = plan
                } else {
                    model.reviewingTransfer = model.offer()
                }
            } label: { Label("Review Add…", systemImage: "plus") }
                .buttonStyle(.borderedProminent).controlSize(.large)
                .disabled(!model.canAdd || model.document.catalogJobs.live != nil ||
                          (model.plan?.transfer?.checkpointBudget != nil && current == nil))
                .keyboardShortcut(.return, modifiers: .command)
                .accessibilityHint(model.addDisabledReason ?? "Review provider access, cost and destination before adding")
        }
    }

    @State private var payerReview: CatalogAcquisitionPlan?
    @State private var confirmingRestart: String?
    @State private var connecting = false
    @State private var findingPlace = false
    @State private var choosingArea: CatalogAreaChoice?

    /// The provider profile the plan is blocked on, when a key is missing.
    var connectProfile: String? {
        for case .credentialMissing(let profile) in model.plan?.blockers ?? [] { return profile }
        return nil
    }
}
