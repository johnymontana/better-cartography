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
                    CatalogDescriptorFacts(descriptor: d, plan: model.isPlanning ? nil : model.plan,
                                           cachedOn: model.plan?.cachedOn ?? model.page?.cachedOn,
                                           preview: preview, areaKind: model.areaKind,
                                           planError: model.isPlanning ? nil : model.planError)
                    VStack(alignment: .leading, spacing: 6) {
                        StudioHeading("Already in this map")
                        StudioProductCoverage(inventory: inventory, dataset: d.id).font(.callout)
                    }
                    // #347: a STAC dataset's scenes, searched on request;
                    // one this build cannot add (#835, Landsat) says why
                    // instead of offering a search.
                    if let reason = d.unavailable {
                        CatalogUnavailableNote(reason: reason)
                    } else if CatalogStac.isStac(d.id) {
                        CatalogStacScenePicker(model: model)
                    }
                    if d.id == CatalogLookoutInventory.datasetID {
                        CatalogLookoutInventorySection(engine: model.document.engine, onEdit: onEdit)
                    }
                    // #354: USGS 3DEP finds its files in The National Map.
                    if d.providerId == "usgs", d.pinnedAssets.isEmpty || d.release.id.hasPrefix("tnm-") {
                        CatalogElevationProductsSection(model: model, descriptor: d, client: model.document.engine)
                    }
                }
                .padding(20)
            }
            .safeAreaInset(edge: .bottom) {
                VStack(alignment: .trailing, spacing: 0) {
                    // Board 05: the running (or last) acquisition's stages
                    // above the Area/Clip/Add bar; empty until a job exists.
                    if d.unavailable == nil, let plan = model.plan {
                        CatalogJobCard(model: model.document.catalogJobs, stages: plan.stages.map(\.rawValue))
                            .background(.regularMaterial, in: .rect(cornerRadius: 10))
                            .padding(.horizontal, 20).padding(.bottom, 8)
                    }
                    CatalogActionBar(model: model)
                }
            }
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
                ("Surface", CatalogText.surface(e.surface)), ("Vertical", "\(e.verticalUnit) · \(e.verticalReference)"),
                ("Native resolution", e.nativeResolutionM.map { "\(CatalogText.degrees($0)) m" } ?? "Unknown · not in the descriptor"),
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

    @MainActor @ViewBuilder
    static func items(_ kind: CatalogAreaKind, polygonHelp: String? = nil) -> some View {
        Text(CatalogAreaKind.mapExtent.title).tag("map_extent")
        Text("Current view").tag("current_view")
        if case .place = kind { Text(kind.title).tag("place") }
        Text("Place…").tag(findPlace)
        choiceItems(kind, polygonHelp: polygonHelp)
    }
}

/// Area, Clip and Add to Map: the bottom bar of the detail view.
@MainActor
struct CatalogActionBar: View {
    @Bindable var model: CatalogSearchModel

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if model.isPlanning {
                Label("Updating plan…", systemImage: "clock").font(.caption).foregroundStyle(.secondary)
            } else if model.planError != nil {
                Button("Retry Plan") { model.replan() }
            } else if let reason = model.addError ?? model.addDisabledReason {
                Text(reason).font(.caption).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) { areaControls; Spacer(); addButton }
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 12) { areaControls }
                    addButton
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 20).padding(.vertical, 12)
        .background(.bar)
    }

    @ViewBuilder private var areaControls: some View {
        Picker("Area", selection: Binding(get: { model.areaKind.name }, set: { name in
            if CatalogAreaPicker.choose(name, model: model, choosing: $choosingArea) { return }
            switch name {
            case "current_view": model.chooseCurrentView()
            case CatalogAreaPicker.findPlace: findingPlace = true
            case "place": break
            default: model.chooseArea(.mapExtent)
            }
        })) {
            CatalogAreaPicker.items(model.areaKind, polygonHelp: model.areaFeatureHelp(polygon: true))
        }
        .frame(minWidth: 122, idealWidth: 166, maxWidth: 208)
        .help("Map extent follows the document; Current view is a snapshot of what the map shows now; Place… finds a place by name through Apple Maps.")
        .popover(isPresented: $findingPlace, arrowEdge: .top) {
            PlaceSearchPopover { candidate in model.choosePlace(candidate); findingPlace = false }
        }
        .catalogAreaChoicePopovers(model: model, choosing: $choosingArea)
        Toggle("Clip to area", isOn: $model.clip)
        if !CatalogAreaChoices.isRaster(model.descriptor) {
            CatalogAreaRulePicker(model: model)
        }
    }

    @ViewBuilder private var addButton: some View {
        if let profile = connectProfile {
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
        } else {
            Button { model.add() } label: { Label("Add to Map", systemImage: "plus") }
                .buttonStyle(.borderedProminent).controlSize(.large)
                .disabled(!model.canAdd)
                .keyboardShortcut(.return, modifiers: .command)
                .accessibilityHint(model.addDisabledReason ?? "Adds a clipped, editable working copy")
        }
    }

    @State private var connecting = false
    @State private var findingPlace = false
    @State private var choosingArea: CatalogAreaChoice?

    /// The provider profile the plan is blocked on, when a key is missing.
    var connectProfile: String? {
        for case .credentialMissing(let profile) in model.plan?.blockers ?? [] { return profile }
        return nil
    }
}
