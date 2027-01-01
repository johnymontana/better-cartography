// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

// Board 04 (native concept v0.2, design/native-v0.2/boards/04-catalog.jpg),
// CAT-01 and CAT-03. Presentation ported from the concept's CatalogView,
// DatasetRow, LicenseBadge and SidebarView; every value comes from the
// engine's search, describe and plan replies.

/// The center of the Catalog workspace: search header, results and detail.
@MainActor
struct CatalogWorkspaceView: View {
    @Bindable var model: CatalogSearchModel
    let preview: CatalogCoveragePreviewModel
    /// The suggested basemap (#361): shown first in Suggested for This Map
    /// when a recipe fits the area.
    @Bindable var recipes: CatalogRecipeModel
    /// Compare up to three results (#779).
    @Bindable var compare: CatalogCompareModel
    @FocusState private var searchFocused: Bool
    @State private var showsDetails = false
    @State private var showingConnections = false

    var body: some View {
        VStack(spacing: 0) {
            if model.collection == .placeNames {
                CatalogPlaceNamesView(catalog: model, places: model.places)
            } else if model.collection == .mySources || model.collection == .projectFolder {
                if model.collection == .projectFolder {
                    projectFolder
                    Divider()
                }
                CatalogLibraryView(model: model, scope: model.collection == .mySources ? "user" : "project")
                    .id(model.collection)
            } else {
                if model.previousDraft != nil {
                    HStack {
                        Text("Reviewing a transfer").font(.callout)
                        Spacer()
                        Button("Restore Previous Search") { model.restoreDraft() }
                    }.padding(.horizontal, 12).padding(.top, 6)
                }
                header
                Divider()
                GeometryReader { proxy in
                    let compact = proxy.size.width < 840
                    let details = compact && showsDetails && model.selectedDatasetId != nil
                    VStack(spacing: 0) {
                        if compact {
                            HStack {
                                Picker("Catalog view", selection: $showsDetails) {
                                    Text("Results").tag(false)
                                    Text("Details").tag(true)
                                }.pickerStyle(.segmented).labelsHidden().frame(width: 200)
                                    .disabled(model.selectedDatasetId == nil)
                                Spacer()
                                planButton
                            }.padding(.horizontal, 14).padding(.vertical, 6)
                            Divider()
                        }
                        // Keep both subtrees mounted while changing the width.
                        // In particular recipe controls and list scroll survive.
                        HStack(spacing: 0) {
                            Group {
                                if model.choosingACS {
                                    CatalogACSSection(model: model)
                                } else if model.comparingCensus {
                                    CatalogCensusSection(model: model)
                                } else {
                                    results
                                }
                            }
                                .frame(width: compact ? proxy.size.width : 318)
                                .frame(width: details ? 0 : nil, alignment: .leading)
                                .clipped().accessibilityHidden(details)
                                .allowsHitTesting(!details).disabled(details)
                            if !compact { Divider() }
                            Group {
                                if model.choosingACS, let review = model.acs.preview {
                                    CatalogACSReviewView(model: model, preview: review)
                                } else {
                                    CatalogDetailView(model: model, preview: preview, inventory: recipes.inventory,
                                                      onEdit: { showsDetails = true })
                                }
                            }
                                .frame(width: compact ? proxy.size.width : nil)
                                .frame(width: compact && !details ? 0 : nil, alignment: .leading)
                                .clipped().accessibilityHidden(compact && !details)
                                .disabled(compact && !details)
                                .allowsHitTesting(!compact || details)
                        }
                    }
                }
            }
        }
        .onAppear {
            model.searchIfNeeded()
            recipes.refresh(area: model.areaKind)
        }
        .onChange(of: model.document.state.revision) {
            compare.invalidate()
            model.documentChanged()
            // A recipe plan is frozen at a revision, as a dataset plan is.
            if model.isActive {
                recipes.inventory.refresh(model.document)
                recipes.refresh(area: model.areaKind)
            }
        }
        .onChange(of: model.areaKind) {
            compare.invalidate()
            recipes.refresh(area: model.areaKind)
        }
        .onChange(of: model.focusRequest) { searchFocused = true }
        .onChange(of: model.acs.preview != nil) {
            if model.choosingACS && model.acs.preview != nil { showsDetails = true }
        }
        .onChange(of: model.reviewRequest) { showsDetails = true }
        .sheet(item: $model.reviewingTransfer, onDismiss: model.endReview) { offer in
            StudioTransferSheet(model: model, offer: offer)
        }
        .sheet(isPresented: $recipes.reviewing) { StudioBasemapPlan(model: recipes) }
        .sheet(isPresented: $showingConnections, onDismiss: {
            if model.choosingACS { model.chooseACS(model.acs.request) }
            model.replan()
        }) {
            CatalogConnectionsSheet(engine: model.document.engine, plan: model.plan)
        }
        .sheet(isPresented: $compare.isPresented) {
            CatalogCompareView(model: compare, chooseBoundary: { model.reviewAlternative($0) })
        }
    }

    private var planButton: some View {
        Button("Plan", systemImage: "sidebar.right") {
            guard let host = model.document.windowForSheet?.windowController as? MapWindowController,
                  host.isCatalogVisible else { return }
            host.presentCatalogInspector()
        }.disabled(model.selectedDatasetId == nil)
            .help("Show the acquisition plan")
    }

    private var projectFolder: some View {
        let folder = model.document.fileURL?.deletingLastPathComponent()
        return HStack(spacing: 12) {
            Button("Back to Catalog", systemImage: "chevron.backward") { model.leaveProjectFolder() }
                .labelStyle(.iconOnly)
                .help("Back to Catalog")
            VStack(alignment: .leading, spacing: 2) {
                Text(folder?.lastPathComponent ?? "Local data").font(.headline)
                    .lineLimit(1).truncationMode(.middle)
                Text("Inspect a file and its companions without saving folder access.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            Spacer()
            Button("Choose Local Data…") {
                model.document.chooseLocalInput(inspect: true, inProjectFolder: true)
            }
            .help("Review layers, sheets and fields before copying or linking data")
        }
        .padding(12)
    }

    // MARK: Search

    private var header: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 15, weight: .medium)).foregroundStyle(.tint)
                    .accessibilityHidden(true)
                TextField("Search datasets by name, theme, column or provider", text: $model.query)
                    .textFieldStyle(.plain).font(.system(size: 15))
                    .focused($searchFocused)
                    .onSubmit {
                        showsDetails = false
                        model.submitQuery(model.query)
                    }
                    .accessibilityLabel("Search the catalog")
                CatalogFilterButton(model: model)
                if !model.query.isEmpty {
                    Button { model.submitQuery("") } label: { Image(systemName: "xmark.circle.fill") }
                        .buttonStyle(.plain).foregroundStyle(.tertiary)
                        .accessibilityLabel("Clear search")
                }
            }
            .padding(.horizontal, 12).frame(height: 32)
            .background(.regularMaterial, in: .capsule)
            .overlay(Capsule().strokeBorder(.separator))
            chipRow
            HStack {
                Label("Search and comparison use cached data. Footprints may contain gaps. Place lookup sends the name to Apple Maps.", systemImage: "lock.shield")
                    .font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("Connections…", systemImage: "key") { showingConnections = true }
                    .accessibilityHint("Check a saved provider account, replace a key or revoke access on this Mac")
            }
        }
        .padding(.horizontal, 16).padding(.vertical, 10)
    }

    /// "Understood as" (#777) or "Filters", the chips and the summary.
    private var chipRow: some View {
        CatalogInterpretationRow(model: model) { chip in CatalogChipView(chip: chip, model: model) }
    }

    // MARK: Results

    private var resultsTitle: String {
        if model.collection == .openStreetMap { return "Liechtenstein · Regional PBF" }
        if model.collection == .suggested && !model.showsSuggestedRecipe { return "Search Results" }
        return model.collection.title
    }

    private var results: some View {
        VStack(spacing: 0) {
            if model.collection == .hydrosheds {
                CatalogHydroView(model: model, compare: compare)
                Divider()
            }
            List(selection: Binding(get: { model.selectedDatasetId }, set: { id in
                // Refiltering a List can emit nil for a hidden row. Keep the
                // existing plan visible until an actual choice supersedes it.
                if let id { model.select(id) }
            })) {
                if model.collection == .administrativeBoundaries {
                    Section("United States") {
                        Button {
                            compare.compareUSStates(area: model.areaKind)
                        } label: {
                            Label("ADM1 · Compare", systemImage: "rectangle.split.3x1")
                        }
                        .disabled(compare.isComparing)
                        .accessibilityHint("Compare full and simplified gbOpen boundaries with GADM for commercial publication")
                        .selectionDisabled()
                    }
                }
                if model.collection == .openStreetMap {
                    Section("OpenStreetMap") {
                        CatalogOSMChooser(model: model).selectionDisabled()
                    }
                }
                Section(resultsTitle) {
                    if model.showsSuggestedRecipe, let summary = recipes.suggested {
                        CatalogRecipeCard(model: recipes, summary: summary)
                            .selectionDisabled()
                    }
                    if let error = model.searchError {
                        VStack(alignment: .leading, spacing: 6) {
                            Label(error, systemImage: "exclamationmark.triangle")
                            Button("Retry Dataset Search") { model.search() }
                        }.selectionDisabled()
                    } else if model.collection == .hydrosheds, model.hydroRegion == nil {
                        Label("Select a region to see available editions.", systemImage: "water.waves")
                            .font(.callout).foregroundStyle(.secondary)
                            .selectionDisabled()
                    } else if model.page != nil, model.visibleHits.isEmpty {
                        Text("No cached descriptor matches. Try fewer words or another collection.")
                            .font(.callout).foregroundStyle(.secondary)
                            .selectionDisabled()
                    }
                    ForEach(model.searchError == nil ? model.visibleHits : []) { hit in
                        CatalogResultRow(hit: hit).tag(hit.datasetId)
                    }
                    if model.collection != .projectFolder,
                       model.collection != .hydrosheds || model.hydroRegion != nil, let page = model.page {
                        HStack {
                            Text("\(page.hits.count) of \(page.total)").monospacedDigit()
                                .help("Exact resolution first, then matched words, imagery and regional relevance, matching fields, title and dataset ID.")
                            Spacer()
                            if model.searchError != nil {
                                Button("Refresh") { model.search() }
                            } else if page.nextCursor != nil {
                                Button("Show More") { model.nextPage() }
                                    .accessibilityHint("Loads the next page without changing selection")
                                    .disabled(!model.canLoadNextPage)
                            }
                        }
                        .font(.callout)
                        .selectionDisabled()
                    }
                }
            }
            .listStyle(.inset)
            .alternatingRowBackgrounds(.disabled)
            .accessibilityLabel("Catalog results")
            Divider()
            CatalogCompareBar(compare: compare, search: model)
        }
    }
}

/// Extra filters are edited as a draft. Apply is a single offline search.
@MainActor
private struct CatalogFilterButton: View {
    let model: CatalogSearchModel
    @State private var editing = false
    @State private var draft = CatalogSearchFilters()

    private func text(_ key: WritableKeyPath<CatalogSearchFilters, String?>) -> Binding<String> {
        Binding(get: { draft[keyPath: key] ?? "" }, set: { value in
            let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
            draft[keyPath: key] = trimmed.isEmpty ? nil : trimmed
        })
    }

    var body: some View {
        let active = model.filters != CatalogSearchFilters()
        Button {
            draft = model.filters
            editing = true
        } label: {
            Image(systemName: active ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
        }
        .buttonStyle(.plain)
        .accessibilityLabel("More catalog filters")
        .accessibilityValue(active ? "Active" : "Any dataset")
        .help("Filter by provider, footprint, release, rights and availability")
        .popover(isPresented: $editing) {
            Form {
                if !draft.datasetIds.isEmpty {
                    LabeledContent("Proposal") { Text("\(draft.datasetIds.count) selected") }
                }
                TextField("Provider ID", text: text(\.provider), prompt: Text("Any, e.g. usgs"))
                Toggle("Footprint overlaps chosen area", isOn: $draft.intersectsArea)
                TextField("Released since", text: text(\.releasedSince), prompt: Text("YYYY-MM-DD"))
                TextField("Released through", text: text(\.releasedUntil), prompt: Text("YYYY-MM-DD"))
                Picker("Rights", selection: text(\.rights)) {
                    Text("Any").tag("")
                    Text("Known").tag("known")
                    Text("Check required").tag("check")
                    Text("Varies").tag("varies")
                }
                Picker("Availability", selection: text(\.availability)) {
                    Text("Any").tag("")
                    Text("Supported in this build").tag("supported")
                    Text("Blocked").tag("blocked")
                    Text("Review required").tag("review")
                }
                Text("Unknown footprints and release dates are excluded when filtered. Review each plan before Add.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                HStack {
                    Button("Reset") { draft = CatalogSearchFilters() }
                    Spacer()
                    Button("Apply") { model.chooseFilters(draft); editing = false }
                        .keyboardShortcut(.defaultAction)
                }
            }
            .padding().frame(width: 360)
        }
    }
}

/// One editable filter chip: data, category, area or release.
@MainActor
private struct CatalogChipView: View {
    let chip: CatalogFilterChip
    @Bindable var model: CatalogSearchModel
    @State private var editing = false
    @State private var draft = ""
    @State private var findingPlace = false
    @State private var choosingArea: CatalogAreaChoice?

    var body: some View {
        Button {
            draft = chip.value; editing = chip.editable
        } label: {
            HStack(spacing: 4) {
                Image(systemName: chip.symbol).accessibilityHidden(true)
                Text(chip.label).foregroundStyle(.secondary)
                Text(chip.value.isEmpty ? "Any" : chip.value).fontWeight(.medium)
            }
            .font(.caption)
            .padding(.horizontal, 8).padding(.vertical, 4)
            .background(.tint.opacity(0.10), in: .capsule)
        }
        .buttonStyle(.plain)
        .disabled(!chip.editable)
        .help(chip.editable ? "Edit the \(chip.label.lowercased()) filter" : "The release the plan pins; read from the descriptor")
        .accessibilityLabel("\(chip.label) filter")
        .accessibilityValue(chip.value.isEmpty ? "Any" : chip.value)
        .popover(isPresented: $editing, arrowEdge: .bottom) {
            editor.padding(12).frame(width: findingPlace || choosingArea != nil ? 340 : 260)
                .onDisappear { findingPlace = false; choosingArea = nil }
        }
    }

    @ViewBuilder private var editor: some View {
        switch chip.kind {
        case .data:
            Picker("Data", selection: Binding(get: { model.collection }, set: { model.chooseCollection($0); editing = false })) {
                Text(CatalogCollection.suggested.title).tag(CatalogCollection.suggested)
                ForEach(model.overtureProducts, id: \.product) { item in
                    Text("Overture · \(item.title)").tag(CatalogCollection.overture(product: item.product))
                }
                Text(CatalogCollection.administrativeBoundaries.title).tag(CatalogCollection.administrativeBoundaries)
                Text(CatalogCollection.openStreetMap.title).tag(CatalogCollection.openStreetMap)
                Text(CatalogCollection.acs.title).tag(CatalogCollection.acs)
                Text(CatalogCollection.census.title).tag(CatalogCollection.census)
                Text(CatalogCollection.naturalEarth.title).tag(CatalogCollection.naturalEarth)
                Text(CatalogCollection.water.title).tag(CatalogCollection.water)
                Text(CatalogCollection.hydrosheds.title).tag(CatalogCollection.hydrosheds)
                Text(CatalogCollection.elevation.title).tag(CatalogCollection.elevation)
                Text(CatalogCollection.imagery.title).tag(CatalogCollection.imagery)
                Text(CatalogCollection.aerial.title).tag(CatalogCollection.aerial)
                Text(CatalogCollection.landCover.title).tag(CatalogCollection.landCover)
                Text(CatalogCollection.placeNames.title).tag(CatalogCollection.placeNames)
                Text(CatalogCollection.mySources.title).tag(CatalogCollection.mySources)
                Text(CatalogCollection.projectFolder.title).tag(CatalogCollection.projectFolder)
                if model.hasServices {
                    Text(CatalogCollection.services.title).tag(CatalogCollection.services)
                }
            }
        case .area:
            if findingPlace {
                PlaceSearchPopover { candidate in model.choosePlace(candidate); findingPlace = false; editing = false }
                    .padding(-12)
            } else if let choice = choosingArea {
                CatalogAreaChoiceInline(model: model, choice: choice) { choosingArea = nil; editing = false }
            } else {
                Picker("Area", selection: Binding(get: { model.areaKind.name }, set: { name in
                    if CatalogAreaPicker.choose(name, model: model, choosing: $choosingArea) {
                        if choosingArea == nil { editing = false }
                        return
                    }
                    switch name {
                    case "current_view": model.chooseCurrentView(); editing = false
                    case CatalogAreaPicker.offlinePlace: editing = false; model.browse(.placeNames)
                    case CatalogAreaPicker.findPlace: findingPlace = true
                    case "place": editing = false
                    default: model.chooseArea(.mapExtent); editing = false
                    }
                })) {
                    CatalogAreaPicker.items(model.areaKind, polygonHelp: model.areaFeatureHelp(polygon: true))
                }
            }
        default:
            VStack(alignment: .leading, spacing: 6) {
                TextField("Words, e.g. roads or rivers", text: $draft)
                    .onSubmit { commit() }
                Text("Added to the search words as you type them.")
                    .font(.caption).foregroundStyle(.secondary)
                HStack { Spacer(); Button("Apply") { commit() }.keyboardShortcut(.defaultAction) }
            }
        }
    }

    private func commit() {
        var edited = chip; edited.value = draft
        model.apply(edited); editing = false
    }
}

/// The licence status as a badge: green when known, orange otherwise.
struct CatalogLicenceBadge: View {
    let status: CatalogLicenceStatus
    let name: String?
    let checkedOn: String??

    init(status: CatalogLicenceStatus, name: String?, checkedOn: String??) {
        self.status = status; self.name = name; self.checkedOn = checkedOn
    }
    init(_ licence: CatalogLicence) {
        self.init(status: licence.status, name: licence.name, checkedOn: .some(licence.checkedOn))
    }

    var body: some View {
        let (icon, color): (String, Color) = switch status {
        case .known: ("checkmark.seal.fill", .green)
        case .check: ("questionmark.diamond.fill", .orange)
        case .varies, .other: ("exclamationmark.triangle.fill", .orange)
        }
        Label(CatalogText.licence(status: status, name: name, checkedOn: checkedOn), systemImage: icon)
            .font(.caption.weight(.medium))
            .foregroundStyle(color)
    }
}

/// The dataset's kind as a tinted symbol.
struct CatalogDatasetIcon: View {
    let geometry: CatalogGeometry
    var size: Double = 32

    var body: some View {
        let (symbol, tint): (String, Color) = switch geometry {
        case .points: ("mappin.and.ellipse", .orange)
        case .lines: ("road.lanes", .indigo)
        case .polygons: ("square.on.square", .teal)
        case .mixed: ("square.stack.3d.up", .purple)
        case .raster: ("mountain.2", .brown)
        case .other: ("questionmark.square", .gray)
        }
        Image(systemName: symbol)
            .font(.system(size: size * 0.48, weight: .semibold))
            .foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(tint.gradient, in: .rect(cornerRadius: size * 0.24))
            .accessibilityHidden(true)
    }
}

/// One search result: provider, geometry, licence, estimate for this area
/// and why it matched. VoiceOver reads it as one element.
struct CatalogResultRow: View {
    let hit: CatalogSearchHit

    var licenceText: String { CatalogText.licence(status: hit.licenceStatus, name: hit.licenceName, checkedOn: nil) }
    var estimateText: String { CatalogText.inArea(hit.estimates) }
    private var reasons: [CatalogMatchReason] { hit.matched.filter { $0.field != "retired_release" } }
    var matchedLines: [String] { CatalogText.matched(reasons) }

    private var scopeText: String? {
        switch hit.coverageMatch {
        case "contains": "Footprint contains requested area"
        case "partial": "Partial footprint overlap"
        case "outside": "Outside advertised footprint"
        case "unknown": "Footprint unknown"
        default: nil
        }
    }

    var accessibilityLabelText: String { "\(hit.title), \(hit.providerName)" }
    var accessibilityValueText: String {
        var parts = [hit.geometry.title, "licence \(licenceStatusWords)", estimateText]
        if let scopeText { parts.append(scopeText) }
        if let reason = hit.unavailable { parts.append("cannot be added: \(reason)") }
        else if hit.listing == "blocked" { parts.append("listed only") }
        if let credential = CatalogText.credentialNeed(hit.credential) { parts.append(credential) }
        if let notice = hit.retiredEditionNotice { parts.append(notice) }
        if hit.matched.isEmpty { parts.append("matched all datasets") }
        else if !reasons.isEmpty {
            parts.append("matched " + reasons.map { "\(CatalogText.fieldTitle($0.field)) \($0.term)" }.joined(separator: ", "))
        }
        return parts.joined(separator: "; ")
    }
    private var licenceStatusWords: String {
        switch hit.licenceStatus {
        case .known: "known, \(hit.licenceName ?? "unnamed")"
        case .check: "unknown, to check"
        case .varies: "varies"
        case .other(let word): word
        }
    }

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            CatalogDatasetIcon(geometry: hit.geometry)
            VStack(alignment: .leading, spacing: 3) {
                HStack {
                    Text(hit.title).font(.body.weight(.medium))
                    if let credential = CatalogText.credentialNeed(hit.credential) {
                        Label(credential, systemImage: "key.fill")
                            .font(.caption2.weight(.semibold)).foregroundStyle(.orange)
                            .padding(.horizontal, 5).padding(.vertical, 1)
                            .background(.orange.opacity(0.14), in: .capsule)
                    }
                }
                Text("\(hit.providerName) · \(hit.geometry.title)").font(.caption).foregroundStyle(.secondary)
                CatalogLicenceBadge(status: hit.licenceStatus, name: hit.licenceName, checkedOn: nil)
                if let reason = hit.unavailable {
                    Label("Not addable · \(reason)", systemImage: "nosign")
                        .font(.caption).foregroundStyle(.secondary).lineLimit(2)
                }
                else if hit.listing == "blocked" {
                    Label("Listed only", systemImage: "nosign").font(.caption)
                }
                if let notice = hit.retiredEditionNotice {
                    Label(notice, systemImage: "clock.arrow.circlepath").font(.caption)
                }
                if let scopeText { Text(scopeText).font(.caption).foregroundStyle(.secondary) }
                Text(estimateText).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                    .help(estimateText)
                ForEach(matchedLines, id: \.self) { line in
                    Label(line, systemImage: "text.magnifyingglass")
                        .font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(accessibilityLabelText)
        .accessibilityValue(accessibilityValueText)
    }
}

/// The sidebar while the Catalog workspace is shown: collections and the
/// cached-descriptor footer.
@MainActor
struct CatalogCollectionsView: View {
    @Bindable var model: CatalogSearchModel
    @State private var localSource: CatalogLocalSource?
    @State private var coverSheet = false

    var body: some View {
        VStack(spacing: 0) {
            List(selection: Binding<CatalogCollection?>(get: { model.collection }, set: { if let c = $0 { model.browse(c) } })) {
                Section {
                    Label(CatalogCollection.suggested.title, systemImage: "sparkles").tag(CatalogCollection.suggested)
                }
                Section("Overture Maps") {
                    ForEach(model.overtureProducts, id: \.product) { item in
                        Label(item.title, systemImage: Self.symbol(item.product))
                            .tag(CatalogCollection.overture(product: item.product))
                    }
                }
                Section("Open Data") {
                    Label(CatalogCollection.water.title, systemImage: "drop").tag(CatalogCollection.water)
                    Label(CatalogCollection.elevation.title, systemImage: "mountain.2").tag(CatalogCollection.elevation)
                    Label(CatalogCollection.imagery.title, systemImage: "photo.on.rectangle.angled").tag(CatalogCollection.imagery)
                    Label(CatalogCollection.aerial.title, systemImage: "airplane").tag(CatalogCollection.aerial)
                    Label(CatalogCollection.administrativeBoundaries.title, systemImage: "map").tag(CatalogCollection.administrativeBoundaries)
                    Label(CatalogCollection.openStreetMap.title, systemImage: "point.topleft.down.to.point.bottomright.curvepath").tag(CatalogCollection.openStreetMap)
                    Label(CatalogCollection.landCover.title, systemImage: "leaf").tag(CatalogCollection.landCover)
                    Label(CatalogCollection.acs.title, systemImage: "chart.bar").tag(CatalogCollection.acs)
                    Label(CatalogCollection.census.title, systemImage: "map").tag(CatalogCollection.census)
                    Label(CatalogCollection.naturalEarth.title, systemImage: "globe.europe.africa").tag(CatalogCollection.naturalEarth)
                    Label(CatalogCollection.hydrosheds.title, systemImage: "water.waves").tag(CatalogCollection.hydrosheds)
                    if model.hasServices {
                        Label(CatalogCollection.services.title, systemImage: "network").tag(CatalogCollection.services)
                    }
                    Button { model.showingRegions = true } label: {
                        Label("Regional Sources…", systemImage: "map")
                    }.buttonStyle(.plain).selectionDisabled()
                    Button { model.showingOutdoors = true } label: {
                        Label("Trails and Public Lands…", systemImage: "figure.hiking")
                    }
                    .buttonStyle(.plain)
                    .selectionDisabled()
                    .accessibilityHint("Compare USFS, BLM and PAD-US offline")
                    Button { model.openDirectory(terms: model.query) } label: {
                        Label("Search Public Catalogs…", systemImage: "globe")
                    }
                    .buttonStyle(.plain)
                    .selectionDisabled()
                    .accessibilityHint("Search cached records or review an online search")
                    Button { model.sourceCandidate = ""; model.addingSource = true } label: {
                        Label("Add Source…", systemImage: "plus.circle")
                    }
                    .buttonStyle(.plain)
                    .selectionDisabled()
                    .accessibilityHint("Inspect a web service, a file or a local folder")
                }
                Section("On This Mac") {
                    Button { coverSheet = true } label: {
                        Label("Land or Water Grid…", systemImage: "square.grid.3x3")
                    }.buttonStyle(.plain).selectionDisabled()
                    Label(CatalogCollection.placeNames.title, systemImage: "mappin.and.ellipse").tag(CatalogCollection.placeNames)
                    Label(CatalogCollection.mySources.title, systemImage: "books.vertical").tag(CatalogCollection.mySources)
                }
                Section("This Project") {
                    Label(CatalogCollection.projectFolder.title, systemImage: "folder").tag(CatalogCollection.projectFolder)
                }
            }
            .listStyle(.sidebar)
            .accessibilityLabel("Catalog collections")
            CatalogFooter(cachedOn: model.page?.cachedOn)
        }
        .onAppear { model.searchIfNeeded() }
        .sheet(isPresented: $model.showingOutdoors) {
            CatalogOutdoorsSheet(engine: model.document.engine, review: model.outdoors, select: model.reviewOutdoorLayers)
        }
        .sheet(isPresented: $coverSheet) { CatalogLocalCoverSheet(document: model.document) }
        .sheet(isPresented: $model.showingRegions) { CatalogRegionSheet(model: model) }
        .sheet(isPresented: $model.showingDirectory, onDismiss: model.directoryDismissed) {
            CatalogDirectorySheet(engine: model.document.engine, review: model.directory,
                                  chooseRegion: model.chooseRegion) { id in
                model.showingDirectory = false
                model.servicesDescribed(kind: "arcgis", selected: id)
            }
        }
        .sheet(isPresented: $model.addingSource, onDismiss: {
            model.sourceCandidate = ""
            localSource?.inspect(in: model.document)
            localSource = nil
            if model.openFeedsAfterSource { model.openDirectory(terms: "", feeds: true) }
        }) {
            CatalogServiceSheet(document: model.document, initialURL: model.sourceCandidate, local: $localSource,
                                review: model.sourceReview, openDirectories: model.choosePublicDirectories) {
                model.servicesDescribed(kind: $0.kind, selected: $1)
            }
        }
    }

    static func symbol(_ product: String) -> String {
        switch product {
        case "places": "mappin.and.ellipse"
        case "buildings": "building.2"
        case "transportation": "road.lanes"
        case "land_cover": "leaf"
        case "base": "water.waves"
        case "divisions": "map"
        case "addresses": "signpost.right"
        default: "square.stack.3d.up"
        }
    }
}

/// "Descriptors cached · <date>": the bundle date the engine reports.
struct CatalogFooter: View {
    let cachedOn: String?
    var text: String { "Descriptors cached · \(cachedOn.map(CatalogText.date) ?? "…")" }

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "internaldrive").foregroundStyle(.secondary).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text("Catalog").font(.caption.weight(.medium))
                Text(text).font(.caption2).foregroundStyle(.secondary)
            }
            Spacer()
        }
        .padding(.horizontal, 14).padding(.vertical, 10)
        .accessibilityElement(children: .combine)
    }
}
