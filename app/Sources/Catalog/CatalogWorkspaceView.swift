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

    var body: some View {
        VStack(spacing: 0) {
            if model.collection == .projectFolder {
                projectFolder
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
                            results
                                .frame(width: compact ? proxy.size.width : 318)
                                .frame(width: details ? 0 : nil, alignment: .leading)
                                .clipped().accessibilityHidden(details)
                                .allowsHitTesting(!details).disabled(details)
                            if !compact { Divider() }
                            CatalogDetailView(model: model, preview: preview, inventory: recipes.inventory, onEdit: { showsDetails = true })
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
            if model.page == nil { model.search() }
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
        .onChange(of: model.reviewRequest) { showsDetails = true }
        .sheet(item: $model.reviewingTransfer, onDismiss: model.endReview) { offer in
            StudioTransferSheet(model: model, offer: offer)
        }
        .sheet(isPresented: $recipes.reviewing) { StudioBasemapPlan(model: recipes) }
        .sheet(isPresented: $compare.isPresented) { CatalogCompareView(model: compare) }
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
        return ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Label(folder?.lastPathComponent ?? "Project Folder", systemImage: "folder")
                    .font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
                Text(folder == nil
                     ? "This map has no saved folder yet. Choose a file or geodatabase to inspect locally."
                     : "Start beside this map. Choose a file or geodatabase to inspect locally.")
                Button("Choose Local Data…") {
                    model.document.chooseLocalInput(inspect: true, inProjectFolder: true)
                }
                Divider()
                Label("Inspection may read matching companion files in this folder. Folder access isn’t saved.",
                      systemImage: "lock").font(.callout).foregroundStyle(.secondary)
                Text("Review layers, sheets and fields before copying data or linking a TIFF. For other raster formats, use File → Import Data.")
                    .font(.callout).foregroundStyle(.secondary)
                Button("Back to Catalog") { model.leaveProjectFolder() }
                    .buttonStyle(.link)
            }.frame(maxWidth: 460, alignment: .leading)
                .padding(24).frame(maxWidth: .infinity, alignment: .leading)
        }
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
            Label {
                Text("Dataset search and comparison use cached data. Place lookup sends the name to Apple Maps.")
            } icon: { Image(systemName: "lock.shield") }
                .font(.caption).foregroundStyle(.secondary)
        }
        .padding(.horizontal, 16).padding(.vertical, 10)
    }

    /// "Understood as" (#777) or "Filters", the chips and the summary.
    private var chipRow: some View {
        CatalogInterpretationRow(model: model) { chip in CatalogChipView(chip: chip, model: model) }
    }

    // MARK: Results

    private var results: some View {
        VStack(spacing: 0) {
            List(selection: Binding(get: { model.selectedDatasetId }, set: { id in
                // Refiltering a List can emit nil for a hidden row. Keep the
                // existing plan visible until an actual choice supersedes it.
                if let id { model.select(id) }
            })) {
                Section(model.collection.title) {
                    if model.collection == .suggested, model.query.isEmpty, let summary = recipes.suggested {
                        CatalogRecipeCard(model: recipes, summary: summary)
                            .selectionDisabled()
                    }
                    if let error = model.searchError {
                        VStack(alignment: .leading, spacing: 6) {
                            Label(error, systemImage: "exclamationmark.triangle")
                            Button("Retry Dataset Search") { model.search() }
                        }.selectionDisabled()
                    } else if model.page != nil, model.visibleHits.isEmpty {
                        Text("No cached descriptor matches. Try fewer words or another collection.")
                            .font(.callout).foregroundStyle(.secondary)
                            .selectionDisabled()
                    }
                    ForEach(model.searchError == nil ? model.visibleHits : []) { hit in
                        CatalogResultRow(hit: hit).tag(hit.datasetId)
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
            Picker("Data", selection: Binding(get: { model.collection }, set: {
                if $0 == .projectFolder { model.browse(.projectFolder) }
                else { model.collection = $0 }
                editing = false
            })) {
                Text(CatalogCollection.suggested.title).tag(CatalogCollection.suggested)
                ForEach(model.overtureProducts, id: \.product) { item in
                    Text("Overture · \(item.title)").tag(CatalogCollection.overture(product: item.product))
                }
                Text(CatalogCollection.naturalEarth.title).tag(CatalogCollection.naturalEarth)
                Text(CatalogCollection.elevation.title).tag(CatalogCollection.elevation)
                Text(CatalogCollection.imagery.title).tag(CatalogCollection.imagery)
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
    var matchedLines: [String] { CatalogText.matched(hit.matched) }

    var accessibilityLabelText: String { "\(hit.title), \(hit.providerName)" }
    var accessibilityValueText: String {
        var parts = [hit.geometry.title, "licence \(licenceStatusWords)", estimateText]
        if let reason = hit.unavailable { parts.append("cannot be added: \(reason)") }
        if let credential = CatalogText.credentialNeed(hit.credential) { parts.append(credential) }
        parts.append(hit.matched.isEmpty ? "matched all datasets"
            : "matched " + hit.matched.map { "\(CatalogText.fieldTitle($0.field)) \($0.term)" }.joined(separator: ", "))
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
    @State private var connectingService = false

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
                    Label(CatalogCollection.elevation.title, systemImage: "mountain.2").tag(CatalogCollection.elevation)
                    Label(CatalogCollection.imagery.title, systemImage: "photo.on.rectangle.angled").tag(CatalogCollection.imagery)
                    Label(CatalogCollection.naturalEarth.title, systemImage: "globe.europe.africa").tag(CatalogCollection.naturalEarth)
                    if model.hasServices {
                        Label(CatalogCollection.services.title, systemImage: "network").tag(CatalogCollection.services)
                    }
                    Button { connectingService = true } label: {
                        Label("Connect a Service…", systemImage: "plus.circle")
                    }
                    .buttonStyle(.plain)
                    .selectionDisabled()
                    .accessibilityHint("Describe a WFS or OGC API Features service by URL")
                }
                Section("On This Mac") {
                    Label(CatalogCollection.projectFolder.title, systemImage: "folder").tag(CatalogCollection.projectFolder)
                }
            }
            .listStyle(.sidebar)
            .accessibilityLabel("Catalog collections")
            CatalogFooter(cachedOn: model.page?.cachedOn)
        }
        .onAppear { if model.page == nil { model.search() } }
        .sheet(isPresented: $connectingService) {
            CatalogServiceSheet(client: model.engineClient) { model.servicesDescribed(kind: $0.kind) }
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
