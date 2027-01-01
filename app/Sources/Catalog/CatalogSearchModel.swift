// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// A collection in the catalog sidebar. The engine filters before paging.
enum CatalogCollection: Hashable, Sendable {
    case suggested
    case overture(product: String)
    case openStreetMap
    case landCover
    case census
    case acs
    case naturalEarth
    case administrativeBoundaries
    case hydrosheds
    case elevation
    case water
    /// Bundled aerial and satellite imagery plus connected STAC collections.
    case imagery
    case aerial
    case mySources
    case placeNames
    case projectFolder
    /// Datasets of the services described in this window (#349).
    case services

    var title: String {
        switch self {
        case .suggested: "Suggested for This Map"
        case .overture(let product): "Overture · \(product.replacingOccurrences(of: "_", with: " ").capitalized)"
        case .openStreetMap: "OpenStreetMap"
        case .landCover: "Land Cover"
        case .census: "US Census"
        case .acs: "ACS five-year"
        case .naturalEarth: "Natural Earth"
        case .administrativeBoundaries: "Administrative Boundaries"
        case .water: "USGS Water Data"
        case .hydrosheds: "HydroSHEDS"
        case .elevation: "Elevation"
        case .imagery: "Imagery"
        case .aerial: "Aerial Imagery"
        case .mySources: "My Sources"
        case .placeNames: "Place names"
        case .projectFolder: "Project Folder"
        case .services: "Connected Services"
        }
    }

    func applying(to filters: CatalogSearchFilters) -> CatalogSearchFilters {
        var result = filters
        switch self {
        case .suggested, .mySources, .projectFolder, .placeNames: break
        case .overture(let product): result.datasetIds = ["overture.\(product)"]
        case .openStreetMap: result.provider = "osm"
        case .landCover: result.datasetIds = ["worldcover.map-2021-v200", "worldcover.map-2020-v100"]
        case .census: result.provider = "census"
        case .acs: result.role = "acs"
        case .naturalEarth: result.role = "natural_earth"
        case .administrativeBoundaries: result.role = "administrative_boundaries"
        case .water: result.datasetIds = [CatalogWater.stations, CatalogWater.observations]
        case .hydrosheds: result.provider = result.provider ?? "hydrosheds"
        case .elevation: result.role = "elevation"
        case .aerial: result.datasetIds = CatalogAerialSurvey.editions
        case .imagery: result.role = "imagery"
        case .services: result.role = "services"
        }
        return result
    }

    /// Whether `hit` belongs here. Suggested is the page as the engine
    /// ordered it; the project folder lists no catalog dataset (board 17).
    func contains(_ hit: CatalogSearchHit) -> Bool {
        switch self {
        case .suggested: true
        case .overture(let product): hit.datasetId == "overture.\(product)"
        case .openStreetMap: hit.datasetId.hasPrefix("osm.") || hit.datasetId.hasPrefix("osm-local.")
        case .landCover: hit.datasetId.hasPrefix("worldcover.")
        case .acs: hit.datasetId.hasPrefix("census.") && hit.datasetId.contains("-2024-") && !hit.datasetId.hasSuffix("-tiger")
        case .census: hit.datasetId.hasPrefix("census.")
        case .naturalEarth: hit.datasetId.hasPrefix("natural-earth.")
        case .administrativeBoundaries: CatalogBoundaryEdition.editions.contains(hit.datasetId)
        case .hydrosheds: hit.datasetId.hasPrefix("hydrosheds.")
        case .aerial: CatalogAerialSurvey.editions.contains(hit.datasetId)
        case .elevation:
            hit.geometry.isRaster && !Self.landCover.contains(hit) && !Self.naturalEarth.contains(hit)
                && !Self.aerial.contains(hit) && !CatalogStac.isStac(hit.datasetId) && !Self.services.contains(hit)
        case .water: [CatalogWater.stations, CatalogWater.observations].contains(hit.datasetId)
        case .imagery: CatalogStac.isStac(hit.datasetId) || Self.aerial.contains(hit)
        case .mySources, .projectFolder, .placeNames: false
        case .services: ["arcgis.", "wfs.", "ogc-features.", "wms.", "wmts."].contains { hit.datasetId.hasPrefix($0) }
        }
    }
}

/// What `Engine.catalogSetServiceLicence` takes (#349).
struct ServiceLicenceRequest: Encodable, Equatable, Sendable {
    var datasetId: String
    var name: String
    var attribution: String
    var url: String?
    /// The terms permit storing copies of a WMS/WMTS layer's images (#348).
    var permitsStorage = false
    var publication: CatalogPublicationReview?
}

/// One editable search chip (data, category, area, release). A submitted
/// sentence fills them (#777, `CatalogQueryInterpretation`: the local model,
/// else keywords); the user edits or removes each one, and an edit always
/// wins over a later model reply. #778 adds area values.
struct CatalogFilterChip: Identifiable, Equatable, Sendable {
    enum Kind: String, Sendable, CaseIterable { case data, category, area, release }
    let kind: Kind
    var value: String
    var editable: Bool
    var id: Kind { kind }

    var label: String {
        switch kind {
        case .data: "Data"
        case .category: "Category"
        case .area: "Area"
        case .release: "Release"
        }
    }
    var symbol: String {
        switch kind {
        case .data: "square.stack.3d.up"
        case .category: "tag"
        case .area: "viewfinder"
        case .release: "clock"
        }
    }
}

/// The catalog workspace's state: search, selection, descriptor and plan.
/// Every value shown comes from the engine's three offline inspections
/// through `client`; the model adds no catalog logic (ADR 0014). It commits
/// nothing and starts nothing: Add goes to `launcher`, the single call site.
@MainActor @Observable
final class CatalogSearchModel {
    // Ephemeral host-only handoff. Never part of Catalog search, map state,
    // a model prompt or a request until the user chooses Inspect.
    var sourceCandidate = ""
    var showingOutdoors = false {
        didSet { if oldValue && !showingOutdoors { outdoors.cancel() } }
    }
    let outdoors = CatalogOutdoorReview()
    var showingRegions = false
    private var regionalReviewRequested = false

    func chooseRegion() {
        guard showingDirectory, directory.control == nil, !directory.saving else { return }
        regionalReviewRequested = true
        showingDirectory = false
    }

    func directoryDismissed() {
        guard regionalReviewRequested else { return }
        regionalReviewRequested = false
        showingRegions = true
    }

    var showingDirectory = false
    var directory = CatalogDirectoryReview()

    private(set) var openFeedsAfterSource = false

    func choosePublicDirectories() {
        guard addingSource else { return }
        openFeedsAfterSource = true
        addingSource = false
    }

    func openDirectory(terms: String, feeds: Bool = false) {
        regionalReviewRequested = false
        openFeedsAfterSource = false
        directory.chooseDirectoryMode(feeds: feeds)
        directory.invalidate()
        directory.terms = terms
        directory.useArea = false
        // The directory can be the first action on a map. Freeze the
        // visible view independently of any selected dataset or plan.
        let e = document.state.extent
        let extent = CatalogBbox(minX: e.minX, minY: e.minY, maxX: e.maxX, maxY: e.maxY)
        do {
            let json = try document.engine.catalogDirectoryViewBounds(extentJson: CatalogJSON.encodeText(extent))
            directory.area = try CatalogJSON.decode(CatalogGeographicBounds.self, from: json)
            directory.areaMessage = nil
        } catch {
            directory.area = nil
            directory.areaMessage = CatalogText.message(error)
        }
        showingDirectory = true
        if !feeds && !directory.query.terms.isEmpty { directory.search(document.engine) }
    }

    var addingSource = false {
        didSet {
            guard oldValue && !addingSource else { return }
            // Invalidate the ticket when the presenter closes, even if
            // AppKit is still animating a change in sheet height.
            sourceReview.clearReport()
            sourceReview.url = ""
            sourceCandidate = ""
        }
    }
    let sourceReview = CatalogSourceReview()

    let document: MapDocument
    let places: CatalogPlacesModel
    private var placeTargetDatasetId: String?
    @ObservationIgnored private let client: any CatalogEngineClient
    @ObservationIgnored var workflowSource: (id: UUID, proposalID: String)?
    @ObservationIgnored private let launcher: any CatalogAcquisitionLauncher

    var query = ""
    /// Extra words from the category chip, appended to the search text.
    var categoryWords = ""
    var collection: CatalogCollection = .suggested {
        didSet {
            if oldValue == .acs && collection != .acs { acs.cancel() }
            if collection == .hydrosheds, oldValue != collection,
               !(oldValue == .projectFolder && beforeProjectFolder == collection) { select(nil) }
        }
    }
    let acs = CatalogACSModel()
    var choosingACS: Bool { collection == .acs && query.isEmpty && categoryWords.isEmpty }
    var hydroRegion: CatalogHydroRegion?
    var hydroLevel = "06"
    var manualCollection = false
    var filters = CatalogSearchFilters()
    private(set) var isSearching = false
    @ObservationIgnored private var loadedRequest: CatalogSearchRequest?
    @ObservationIgnored private var loadedRevision: UInt64?
    let pageSize: UInt32
    var selectedDatasetId: String? {
        didSet { if selectedDatasetId != oldValue { reviewingJobID = nil } }
    }
    private(set) var censusRequest = CatalogCensusRequest(level: "county", vintage: 2025, product: "tiger")
    private(set) var censusReview: CatalogCensusReview?
    private(set) var censusError: String?
    @ObservationIgnored private var censusSequence: UInt64 = 0
    var comparingCensus: Bool { collection == .census && query.isEmpty && categoryWords.isEmpty }
    private(set) var areaKind: CatalogAreaKind = .mapExtent {
        didSet { if areaKind != oldValue { invalidateAreaChoices() } }
    }
    var clip = true { didSet { if clip != oldValue { replan() } } }
    /// With clip: intersect or cut (#778); each change plans again.
    var areaRule: CatalogAreaRule = .intersect { didSet { if areaRule != oldValue { replan() } } }
    var layerName: String? { didSet { if layerName != oldValue { replan() } } }
    var terrainPreferences = CatalogTerrainPreferences() {
        didSet {
            if terrainPreferences != oldValue {
                terrainChoice = nil
                terrainCrossing = nil
                if let id = selectedDatasetId, CatalogTerrainOptions.includes(id) { replan() }
            }
        }
    }
    private(set) var terrainChoice: CatalogTerrainOptions.Choice?
    private(set) var terrainCrossing: CatalogAreaKind?
    /// The federal STAC request is independent of USGS project searches.
    private(set) var surveyChoice = CatalogSwissChoice()
    private(set) var isFindingSwissSurveys = false
    @ObservationIgnored private var swissSurveyControl: ServiceDescribeControl?
    /// A STAC dataset's imagery (#347): sent with every plan of one.
    private(set) var imagery = CatalogImageryRequest()
    private var waterSelection: CatalogWaterSelection?
    /// Nil retains the full schema and the original plan identity.
    private(set) var overture: CatalogOvertureOptions?
    /// The latest scene search, after the user clicked Find Scenes….
    private(set) var sceneSearch: CatalogSceneSearch?
    private(set) var scenePreviews: [String: CatalogSceneReadResult] = [:]
    private(set) var sceneRead: CatalogSceneRead?
    @ObservationIgnored private var pixelControl: ServiceDescribeControl?
    private(set) var sceneSearchError: String?
    private(set) var isSearchingScenes = false
    @ObservationIgnored private var sceneControl: ServiceDescribeControl?
    @ObservationIgnored private var sceneSequence: UInt64 = 0
    @ObservationIgnored private var sceneRevision: UInt64?
    /// Per-document, keyed by engine identity, never by display title.
    private struct ProductInputs {
        let name: String?
        let imagery: CatalogImageryRequest
        let ogc: CatalogOgcImageryRequest
        let search: CatalogSceneSearch?
        let sceneRevision: UInt64?
        let areaVersion: UInt64
    }
    @ObservationIgnored private var choices: [String: ProductInputs] = [:]
    private(set) var areaVersion: UInt64 = 0
    @ObservationIgnored private var lastExtent: ViewExtent
    @ObservationIgnored private var lastCRS: String
    private(set) var sceneNotice: String?
    private(set) var products: [String: CatalogElevationProductSearch] = [:]

    private var productVersions: [String: UInt64] = [:]
    private var needsSelection = Set<String>()

    /// An engine may retain its previous selection when the new search
    /// encounters a conflict. Never authorize that old release by accident.
    func beginProducts(_ id: String) {
        guard id == selectedDatasetId else { return }
        needsSelection.insert(id)
    }

    func remember(_ result: CatalogElevationProductSearch) {
        let id = result.datasetId
        guard id == selectedDatasetId else { return }
        products[id] = result
        productVersions[id] = areaVersion
        guard result.stored, result.selection?.datasetId == id else {
            needsSelection.insert(id)
            return
        }
        needsSelection.remove(id)
        reloadSource(id)
    }

    var productSearch: CatalogElevationProductSearch? {
        guard let id = selectedDatasetId, let search = products[id] else { return nil }
        if productVersions[id] == areaVersion { return search }
        // A smaller area may still use the pinned files. Let the engine
        // decide whether that search still covers the requested region.
        guard search.stored, !isPlanning, let plan, plan.acquirable,
              plan.release == search.selection?.release else { return nil }
        return search
    }

    private var needsProductReview: Bool {
        guard let id = selectedDatasetId else { return false }
        if needsSelection.contains(id) { return true }
        guard let search = products[id], let plan else { return false }
        return search.selection?.release != plan.release
    }

    private func invalidateAreaChoices() {
        areaVersion &+= 1
        let hadScenes = !imagery.scenes.isEmpty
        invalidateScenes()
        if hadScenes {
            sceneNotice = "Area changed. Find scenes again to check coverage."
        }
    }

    private(set) var surveySearch: CatalogElevationProductSearch?
    private(set) var surveyError: String?
    private(set) var findingSurveys = false
    @ObservationIgnored private var surveyControl: ServiceDescribeControl?

    /// A WMS/WMTS dataset's options (#348); each change plans again.
    var ogcImagery = CatalogOgcImageryRequest() { didSet { if ogcImagery != oldValue { replan() } } }

    private(set) var page: CatalogSearchPage?
    /// Every bundled dataset, from `loadIndex()` or the first search with no
    /// words: the sidebar's Overture products, the Data chip's choices, the
    /// compare titles and the local model's dataset list read it.
    private(set) var index: [CatalogSearchHit] = []
    @ObservationIgnored private var indexLoad: Task<Void, Never>?
    private(set) var searchError: String?
    private(set) var descriptor: CatalogDatasetDescriptor?
    // Print intent lives on the document's workspace, independent of canvas
    // zoom and of asynchronous plan refreshes for another map extent.
    var earth = CatalogNaturalEarthIntent()
    var earthReviewReason: String? {
        guard let edition = descriptor?.naturalEarth else { return nil }
        if earth.theme != edition.theme || (edition.theme == "boundaries" && earth.boundary != edition.boundary) {
            return "Choose an available layer in Compare scales before adding."
        }
        return nil
    }
    private(set) var describeError: String?
    private(set) var plan: CatalogAcquisitionPlan?
    /// The plan exactly as the engine returned it: what Add hands on.
    private(set) var planJSON: String?
    private(set) var planError: String?
    private(set) var addError: String?
    private(set) var isPlanning = false
    /// Whether the workspace is shown. While it is hidden a document change
    /// neither searches nor plans; showing it catches up.
    @ObservationIgnored var isActive = false
    /// Bumped when the workspace is shown: the search field takes focus.
    private(set) var focusRequest: UInt64 = 0
    func requestSearchFocus() { focusRequest &+= 1 }

    @ObservationIgnored private var searchSequence: UInt64 = 0
    @ObservationIgnored private var selectSequence: UInt64 = 0
    @ObservationIgnored private var planSequence: UInt64 = 0
    @ObservationIgnored private var inFlight: [UInt64: Task<Void, Never>] = [:]
    @ObservationIgnored private var taskCounter: UInt64 = 0
    /// How the submitted sentence was understood (#777).
    var interpretationState = CatalogInterpretationState()
    /// The local model for sentences; `nil` uses keywords only.
    @ObservationIgnored var interpreter: (any CatalogQueryInterpreting)?
    @ObservationIgnored var interpretationRun = CatalogInterpretationRun()

    init(document: MapDocument, client: any CatalogEngineClient, launcher: any CatalogAcquisitionLauncher,
         pageSize: UInt32 = 50) {
        self.pageSize = pageSize
        places = CatalogPlacesModel(engine: document.engine)
        self.document = document; self.client = client; self.launcher = launcher
        lastExtent = document.state.extent
        lastCRS = document.state.crs
    }

    // MARK: Derived presentation

    /// The page's hits in the chosen collection, in the engine's order.
    var visibleHits: [CatalogSearchHit] {
        guard !showingLocalCollection, !comparingCensus, !choosingACS else { return [] }
        let hits = page?.hits ?? []
        guard collection == .hydrosheds else { return hits }
        guard loadedRequest == searchRequest else { return [] }
        return hydroIDs.compactMap { id in hits.first { $0.datasetId == id } }
    }

    /// An area can suggest a basemap while browsing. A text or facet search
    /// should start with its matching datasets, even in the default collection.
    var showsSuggestedRecipe: Bool {
        collection == .suggested && filters == CatalogSearchFilters() && searchRequest.text.isEmpty
    }

    private var showingLocalCollection: Bool { collection == .mySources || collection == .projectFolder || collection == .placeNames }

    func chooseCollection(_ value: CatalogCollection) {
        if [CatalogCollection.mySources, .projectFolder, .placeNames, .census, .acs, .water].contains(value) {
            browse(value)
            return
        }
        interpretationState.userEdited = true
        collection = value
        manualCollection = value != .suggested
        filters.datasetIds = []
        filters.role = nil
        search()
    }

    func chooseFilters(_ value: CatalogSearchFilters) {
        interpretationState.userEdited = true
        filters = value
        search()
    }

    /// Filtering preserves the previous plan. Add to Comparison belongs
    /// to the results list, so its target must also be visible there.
    var comparisonSource: CatalogDatasetDescriptor? {
        guard searchError == nil, let descriptor, descriptor.id == selectedDatasetId,
              visibleHits.contains(where: { $0.datasetId == descriptor.id }) else { return nil }
        return descriptor
    }

    /// The engine client, for Connect a Service's sheet.
    var engineClient: any CatalogEngineClient { client }

    /// Whether this window has described a service: the sidebar lists its
    /// collection then.
    private(set) var hasServices = false

    /// A service was described (#349): its datasets are in the engine's
    /// catalog now; browse them. A STAC catalog's collections are imagery
    /// (#835), listed under Open Data → Imagery beside the bundled ones.
    func servicesDescribed(kind: String? = nil, selected: String? = nil, expectedRelease: String? = nil) {
        if let selected {
            if kind != "stac" { hasServices = true }
            reviewSavedSource(selected, expectedRelease: expectedRelease)
            return
        }
        if kind == "stac" {
            browse(.imagery)
            return
        }
        hasServices = true
        browse(.services)
    }

    /// Whether the selected dataset is a connected service's whose plan is
    /// blocked by its licence: the plan inspector offers Record Licence
    /// (`catalog.service_licence.set`, the user's own entry).
    var canRecordServiceLicence: Bool {
        // Never offer a licence entry to bypass a provider or account blocker.
        guard let id = selectedDatasetId,
              ["arcgis.", "wfs.", "ogc-features.", "wms.", "wmts.", "stac."].contains(where: { id.hasPrefix($0) }),
              descriptor?.unavailable == nil,
              let plan else { return false }
        if plan.licence.publication != nil { return true }
        return plan.blockers.contains {
            switch $0 {
            case .licenceToCheck, .licenceVaries: true
            default: false
            }
        }
    }

    /// Record the licence the user entered for the selected service
    /// dataset, then describe and plan it again. Returns the engine's
    /// refusal as text, or `nil` when it was recorded.
    func recordServiceLicence(name: String, attribution: String, url: String?,
                              permitsStorage: Bool = false, publication: CatalogPublicationReview? = nil,
                              expectedDataset: String? = nil) async -> String? {
        guard let datasetId = selectedDatasetId else { return "Choose a dataset first." }
        if let expectedDataset, expectedDataset != datasetId {
            return "The selected dataset changed. Review its terms again."
        }
        let client = client
        do {
            let request = ServiceLicenceRequest(datasetId: datasetId, name: name, attribution: attribution, url: url,
                                                permitsStorage: permitsStorage, publication: publication)
            let json = try CatalogJSON.encodeText(request)
            _ = try await Task.detached { try client.catalogSetServiceLicence(requestJson: json) }.value
        } catch { return CatalogText.message(error) }
        search() // Licence filters and the catalog snapshot may have changed.
        guard datasetId == selectedDatasetId else { return nil }
        // Refresh this source without clearing the layer name or imagery choices.
        reloadSource(datasetId)
        return nil
    }

    /// The Overture products of the bundle, for the sidebar.
    var overtureProducts: [(product: String, title: String)] {
        index.filter { $0.datasetId.hasPrefix("overture.") }
            .map { (String($0.datasetId.dropFirst("overture.".count)), $0.title) }
    }

    var chips: [CatalogFilterChip] {
        get {
            let release = descriptor.map { CatalogText.release($0.release) } ?? "Choose a dataset"
            return [
                CatalogFilterChip(kind: .data, value: collection.title, editable: true),
                CatalogFilterChip(kind: .category, value: categoryWords, editable: true),
                CatalogFilterChip(kind: .area, value: areaKind.title, editable: true),
                CatalogFilterChip(kind: .release, value: release, editable: false),
            ]
        }
        set {
            // Only a changed chip applies: re-applying an unchanged
            // "Current view" would replace its frozen snapshot and plan again.
            let current = Dictionary(uniqueKeysWithValues: chips.map { ($0.kind, $0.value) })
            for chip in newValue where chip.editable && chip.value != current[chip.kind] { apply(chip) }
        }
    }

    /// An edited chip. Data names a collection (by title, or `Suggested`
    /// when cleared); category is extra search words; area is a kind by
    /// title. The release is the engine's pinned release and not editable.
    func apply(_ chip: CatalogFilterChip) {
        let value = chip.value.trimmingCharacters(in: .whitespacesAndNewlines)
        if chip.editable { interpretationState.userEdited = true }
        switch chip.kind {
        case .data:
            let all: [CatalogCollection] = [.suggested, .openStreetMap, .census, .acs, .naturalEarth,
                                            .administrativeBoundaries, .hydrosheds, .elevation, .water, .imagery,
                                            .aerial, .landCover, .mySources, .placeNames, .projectFolder, .services]
                + overtureProducts.map { .overture(product: $0.product) }
            let match = all.first { $0.title.localizedCaseInsensitiveCompare(value) == .orderedSame }
            if value.isEmpty { chooseCollection(.suggested) } else if let match { chooseCollection(match) }
        case .category:
            guard value != categoryWords else { return }
            categoryWords = value; search()
        case .area:
            if value.localizedCaseInsensitiveCompare(CatalogAreaKind.mapExtent.title) == .orderedSame {
                chooseArea(.mapExtent)
            } else if value.localizedCaseInsensitiveCompare("Current view") == .orderedSame {
                chooseCurrentView()
            }
        case .release: break
        }
    }

    /// A regional transfer must be confirmed at its full cost for this plan.
    var confirmedOSMPlan: String?

    private var hydroSelectionHidden: Bool {
        collection == .hydrosheds && selectedDatasetId != nil
            && !visibleHits.contains { $0.datasetId == selectedDatasetId }
    }

    private var requiresSurveyChoice: Bool {
        guard selectedDatasetId == CatalogSurveyChoice.dataset || selectedDatasetId == CatalogSeamlessTile.dataset else { return false }
        guard !findingSurveys, surveyError == nil, let found = surveySearch, found.datasetId == selectedDatasetId, found.stored,
              let selection = found.selection, let plan, found.area.bounds == plan.area.bounds,
              plan.release.id == selection.release.id else { return true }
        return false
    }

    var reviewingTransfer: StudioTransferOffer?
    private(set) var reviewRequest = 0
    private var issuedPlan: (id: UUID, sequence: UInt64, document: String, revision: Int)?

    func offer() -> StudioTransferOffer? {
        guard canAdd, let plan, plan.connectionScope?.cost != "aws_requester_pays" else { return nil }
        let sheet = transferOffer(plan)
        issuedPlan = (sheet.id, planSequence, document.engine.documentLifecycleControl().documentId(), document.state.revision)
        addError = nil
        return sheet
    }

    func endReview() { issuedPlan = nil }

    func isCurrent(_ offer: StudioTransferOffer) -> Bool {
        guard let issuedPlan, issuedPlan.id == offer.id, issuedPlan.sequence == planSequence,
              issuedPlan.revision == document.state.revision, offer.plan == plan, canAdd else { return false }
        let lifecycle = document.engine.documentLifecycleControl()
        return !lifecycle.isClosed() && issuedPlan.document == lifecycle.documentId()
    }

    func confirm(_ offer: StudioTransferOffer) -> String? {
        guard isCurrent(offer) else { return nil }
        return add()
    }

    private func transferOffer(_ plan: CatalogAcquisitionPlan) -> StudioTransferOffer {
        StudioTransferOffer(plan: plan, raster: CatalogAreaChoices.isRaster(descriptor),
                            attributionRequired: descriptor?.attributionRequired,
                            fees: descriptor?.service?.ogcImagery?.fees)
    }

    private var transferNotice: String? {
        guard let plan else { return nil }
        return document.catalogJobs.notice(for: plan)
    }

    // Keep checked IDs in mosaic order while refreshing, but do not let a
    // cancelled or failed search turn a hidden selection back into an Add.
    // A restored transfer can have explicit IDs without a picker search.
    private var needsSceneReview: Bool {
        sceneRevision != nil && sceneSearch == nil && !imagery.scenes.isEmpty
    }

    var canAdd: Bool {
        if choosingACS, selectedDatasetId != acs.request.boundaryId || acs.loading || acs.preview != nil { return false }
        if comparingCensus, censusReview?.choices.contains(where: { $0.datasetId == selectedDatasetId }) != true {
            return false
        }
        guard earthReviewReason == nil, !requiresSurveyChoice, !hydroSelectionHidden else { return false }
        // A new search can replace scene IDs and a pixel read can change
        // the reviewed evidence. Wait for the resulting plan before Add.
        guard collection != .projectFolder, !document.isLocked, !needsProductReview,
              let plan, plan.datasetId == selectedDatasetId, planJSON != nil,
              planError == nil, !isPlanning, !isSearchingScenes, !needsSceneReview, sceneRead == nil,
              plan.acquirable, plan.blockers.isEmpty else { return false }
        if plan.providerId == "osm", confirmedOSMPlan != plan.planId { return false }
        return terrainReviewReason(plan) == nil && launcher.availability == .available && transferNotice == nil
    }

    /// Why Add is disabled: the plan's refusal, its first blocker, or this
    /// build's missing acquisition job; `nil` when Add is enabled or nothing
    /// is selected.
    var addDisabledReason: String? {
        if document.isLocked { return "Unlock this map before adding data." }
        if isPlanning { return "Updating the plan for your inputs…" }
        if isSearchingScenes || sceneRead != nil { return "Finish or cancel the scene review before Add." }
        if needsSceneReview { return "Use Find Scenes to review the selected scenes again, or clear the selection." }
        if let earthReviewReason { return earthReviewReason }
        if let planError { return planError }
        if needsProductReview { return "Find products and resolve conflicts before adding this release." }
        if hydroSelectionHidden { return "Choose a HydroSHEDS product that matches the current region and filters." }
        if requiresSurveyChoice {
            return selectedDatasetId == CatalogSeamlessTile.dataset
                ? "Show source footprints to check S1M coverage for this area."
                : "Find surveys and choose a project for this area."
        }
        guard let plan else { return nil }
        if let blocker = plan.blockers.first { return blocker.reason }
        if plan.providerId == "osm", confirmedOSMPlan != plan.planId { return "Confirm the whole regional PBF before Add." }
        if let reason = terrainReviewReason(plan) { return reason }
        if let transferNotice { return transferNotice }
        if case .notInThisBuild(let reason) = launcher.availability { return reason }
        return nil
    }

    // MARK: Inspections

    /// Local inspection temporarily covers the current provider plan.
    private var beforeProjectFolder: CatalogCollection?

    func leaveProjectFolder() {
        guard collection == .projectFolder else { return }
        collection = beforeProjectFolder ?? .suggested
        beforeProjectFolder = nil
    }

    /// A sidebar collection: browse all of it (the search words are
    /// cleared, so a collection is never emptied by an earlier query), then
    /// select its first dataset. USGS Water Data starts with monitoring
    /// locations so the user can confirm stations before requesting readings.
    func browse(_ collection: CatalogCollection) {
        if collection == .projectFolder {
            if self.collection != .projectFolder { beforeProjectFolder = self.collection }
            self.collection = collection
            return
        }
        if self.collection == .projectFolder, collection == beforeProjectFolder {
            leaveProjectFolder()
            return
        }
        beforeProjectFolder = nil
        if collection == .placeNames, self.collection != collection {
            placeTargetDatasetId = selectedDatasetId
        }
        self.collection = collection
        manualCollection = collection != .suggested
        filters.datasetIds = []; filters.role = nil
        if collection == .water {
            filters = CatalogSearchFilters()
            select(nil)
        }
        query = ""; categoryWords = ""
        resetInterpretation()
        if collection == .acs {
            searchSequence &+= 1
            isSearching = false
            chooseACS(acs.request)
            return
        }
        if collection == .census {
            searchSequence &+= 1
            isSearching = false
            reviewCensus(level: censusRequest.level, year: censusRequest.vintage)
            return
        }
        if showingLocalCollection {
            searchSequence &+= 1
            isSearching = false
            select(nil)
            return
        }
        let selection = selectSequence
        startSearch { [weak self] in
            guard let self, self.collection == collection,
                  self.selectSequence == selection, self.searchError == nil,
                  let first = self.visibleHits.first else { return }
            if collection == .water, self.visibleHits.contains(where: { $0.datasetId == CatalogWater.stations }) {
                self.select(CatalogWater.stations)
            } else {
                self.select(first.datasetId)
            }
        }
    }

    func chooseACS(_ request: CatalogACSRequest) {
        guard choosingACS else { return }
        acs.choose(request)
        select(request.boundaryId)
        track { [weak self] in
            guard let self, self.choosingACS, self.acs.request == request else { return }
            await self.acs.inspect(self.document)
        }
    }

    func chooseHydro(_ region: CatalogHydroRegion?, level: String) {
        guard collection == .hydrosheds else { return }
        let family = selectedDatasetId?.split(separator: "-").first
        hydroRegion = region
        hydroLevel = level
        select(nil)
        let selection = selectSequence
        startSearch { [weak self] in
            guard let self, self.collection == .hydrosheds, self.selectSequence == selection else { return }
            let matches = self.visibleHits.map(\.datasetId)
            self.select(matches.first { $0.split(separator: "-").first == family } ?? matches.first)
        }
    }

    /// A stale response must never enable Add for an earlier geography.
    func reviewCensus(level: String, year: Int) {
        guard comparingCensus else { return }
        // Activity already selected the reviewed product. Refresh the
        // comparison without replacing a cartographic choice with TIGER.
        let retainSelection = restoringInputs
        if !retainSelection { select(nil) }
        censusSequence &+= 1
        let sequence = censusSequence
        let selection = selectSequence
        let request = CatalogCensusRequest(level: level, vintage: year, product: "tiger")
        censusRequest = request
        censusError = nil
        censusReview = nil
        let engine = document.engine
        track { [weak self] in
            do {
                let json = try CatalogJSON.encodeText(request)
                let response = try await Task.detached { try engine.catalogCensusReview(requestJson: json) }.value
                let review = try CatalogJSON.decode(CatalogCensusReview.self, from: response)
                guard let self, self.comparingCensus, sequence == self.censusSequence,
                      selection == self.selectSequence else { return }
                self.censusReview = review
                if !retainSelection { self.select(review.selectedId) }
            } catch {
                guard let self, self.comparingCensus, sequence == self.censusSequence,
                      selection == self.selectSequence else { return }
                self.censusError = CatalogText.message(error)
            }
        }
    }

    /// Keep the current list when it includes the requested alternative.
    /// A proposal or saved source may have pinned just the previous edition.
    func reviewAlternative(_ id: String) {
        if !isSearching, loadedRequest == searchRequest, visibleHits.contains(where: { $0.datasetId == id }) {
            select(id)
        } else {
            reviewSavedSource(id)
        }
    }

    /// Match the reviewed ID on the engine side, independently of earlier
    /// facets and pagination. A newer search or selection wins.
    func reviewSavedSource(_ id: String, water: CatalogWaterSelection? = nil, expectedRelease: String? = nil) {
        resetInterpretation()
        collection = .suggested
        manualCollection = false
        categoryWords = ""
        query = id
        filters = CatalogSearchFilters(datasetIds: [id])
        select(nil)
        let selection = selectSequence
        startSearch { [weak self] in
            guard let self, self.selectSequence == selection, self.collection == .suggested else { return }
            let hit = self.visibleHits.first { $0.datasetId == id }
            if let expectedRelease, hit?.releaseId != expectedRelease {
                self.searchError = "This layer changed or is no longer available. Inspect it again before choosing an edition."
                return
            }
            guard hit != nil else { return }
            self.select(id, water: water)
        }
    }

    func searchIfNeeded() {
        if page == nil, !isSearching, !showingLocalCollection { search() }
    }

    func search() {
        if choosingACS, selectedDatasetId != acs.request.boundaryId { chooseACS(acs.request) }
        if comparingCensus, censusError == nil,
           censusReview?.choices.contains(where: { $0.datasetId == selectedDatasetId }) != true {
            reviewCensus(level: censusRequest.level, year: censusRequest.vintage)
        }
        if showingLocalCollection {
            // Local collections have their own search fields. A submitted catalog
            // query here comes from the command bar.
            guard !query.isEmpty else { return }
            collection = .suggested
            manualCollection = false
        }
        startSearch()
    }

    /// Append in place. Existing row IDs, selection and the scroll anchor survive.
    var canLoadNextPage: Bool {
        !showingLocalCollection && !comparingCensus && !choosingACS && collection != .hydrosheds
            && !isSearching && page?.nextCursor != nil && loadedRequest == searchRequest
            && loadedRevision == UInt64(clamping: document.state.revision)
    }

    func nextPage() {
        guard canLoadNextPage, let cursor = page?.nextCursor else { return }
        startSearch(cursor: cursor)
    }

    private var searchRequest: CatalogSearchRequest {
        // Interpretation drops numeric words. Keep literal edition IDs from
        // the user's sentence even when the local model omits the release.
        let current = interpretationState.current.flatMap { $0.query == query ? $0 : nil }
        var terms: [String] = []
        if filters.datasetIds.isEmpty {
            terms = searchTerms
            if current != nil {
                terms += CatalogKeywordInterpreter.editions(in: query)
            }
        } else if let retired = current?.releaseHint {
            // Named proposals keep every exact ID. Only the verified
            // replacement notice survives as a search qualifier.
            terms = [retired]
        }
        let words = terms.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }.joined(separator: " ")
        var effective = collection.applying(to: filters)
        var limit = pageSize
        if collection == .hydrosheds, let region = hydroRegion {
            // Filter before paging. The three family rows form one comparison.
            effective.datasetIds = region.ids(level: hydroLevel)
            limit = max(limit, UInt32(effective.datasetIds.count))
        }
        return CatalogSearchRequest(text: words, area: areaKind,
                                    limit: limit, filters: effective)
    }

    /// Fill `index` from its own search with no words and no area, once.
    /// It is not tied to the search sequence: a query submitted in the same
    /// turn as the first search (⌘K "Find …", #777) supersedes that search,
    /// and the index must not depend on it. A failed load is retried next time.
    func loadIndex() {
        guard index.isEmpty, indexLoad == nil else { return }
        let client = client
        indexLoad = Task { @MainActor [weak self] in
            let hits = try? await Task.detached {
                var request = CatalogSearchRequest(text: "", area: nil, limit: 50,
                                                   filters: CatalogSearchFilters(role: "bundled"))
                var hits: [CatalogSearchHit] = []
                repeat {
                    let result = try client.catalogSearch(requestJson: CatalogJSON.encodeText(request))
                    let page = try CatalogJSON.decode(CatalogSearchPage.self, from: result)
                    hits.append(contentsOf: page.hits)
                    request.cursor = page.nextCursor
                } while request.cursor != nil
                return hits
            }.value
            guard let self else { return }
            if let hits, self.index.isEmpty { self.index = hits }
            self.indexLoad = nil
        }
    }

    /// The index load in flight, if any.
    func waitForIndex() async { await indexLoad?.value }

    /// Invalidate older replies synchronously, even if the worker has yet to run.
    private func startSearch(cursor: String? = nil, applied: (@MainActor () -> Void)? = nil) {
        searchSequence &+= 1
        let sequence = searchSequence
        let request = searchRequest
        let submittedRevision = UInt64(clamping: document.state.revision)
        let client = client, engine = document.engine
        isSearching = true
        track { [weak self] in
            // Multiple chip edits in one turn only need the final request.
            guard self?.searchSequence == sequence else { return }
            let (revision, reply) = await Task.detached {
                // Native history refreshes the observable state asynchronously.
                // Read the engine revision on the worker just before searching.
                let revision = engine.revision()
                let reply = Result<CatalogSearchPage, Error> {
                    var next = request
                    next.cursor = cursor
                    let text = try client.catalogSearch(requestJson: CatalogJSON.encodeText(next))
                    return try CatalogJSON.decode(CatalogSearchPage.self, from: text)
                }
                return (revision, reply)
            }.value
            guard let self, sequence == self.searchSequence else { return }
            self.isSearching = false
            let current = UInt64(clamping: self.document.state.revision)
            // The mirror can still be catching up to an edit made before
            // this search. A cursor always needs the original page's revision.
            guard request == self.searchRequest,
                  current == revision || (current == submittedRevision && current < revision),
                  cursor == nil || self.loadedRevision == revision else { return }
            switch reply {
            case .success(var page):
                if let cursor {
                    guard let previous = self.page, previous.nextCursor == cursor,
                          Int(page.offset) == previous.hits.count, previous.total == page.total else { return }
                    page.hits = previous.hits + page.hits
                    page.offset = 0
                }
                self.page = page
                self.loadedRequest = request
                self.loadedRevision = revision
                self.searchError = nil
                if page.text.isEmpty && self.collection == .suggested && self.index.isEmpty { self.loadIndex() }
                applied?()
            case .failure(let error):
                self.searchError = CatalogText.message(error)
                if cursor == nil { self.page = nil }
            }
        }
    }

    /// Select a dataset: describe it, then plan it for the chosen area.
    func select(_ datasetId: String?, water: CatalogWaterSelection? = nil) {
        if datasetId == selectedDatasetId, descriptor?.id == datasetId {
            if planError != nil && !isPlanning { replan() }
            return
        }
        if let previous = selectedDatasetId {
            choices[previous] = ProductInputs(name: layerName, imagery: imagery, ogc: ogcImagery,
                                              search: sceneSearch, sceneRevision: sceneRevision, areaVersion: areaVersion)
        }
        waterSelection = datasetId == CatalogWater.observations ? water : nil
        confirmedOSMPlan = nil
        stopSwissSurveySearch()
        surveyChoice = CatalogSwissChoice()
        resetSurvey()
        if datasetId != selectedDatasetId {
            overture = nil
            terrainChoice = nil
            terrainCrossing = nil
        }
        selectedDatasetId = datasetId
        selectSequence &+= 1
        descriptor = nil; describeError = nil
        plan = nil; planJSON = nil; planError = nil; addError = nil
        // A plan still in flight for the previous dataset must never apply
        // under this selection.
        planSequence &+= 1; isPlanning = false
        invalidateScenes()
        sceneNotice = nil
        let saved = datasetId.flatMap { choices[$0] }
        layerName = saved?.name
        imagery = saved?.imagery ?? CatalogImageryRequest()
        if saved?.areaVersion == areaVersion,
           saved?.sceneRevision == nil || saved?.sceneRevision == document.engine.revision() {
            sceneRevision = saved?.sceneRevision
            sceneSearch = saved?.search
        } else if !imagery.scenes.isEmpty {
            imagery.scenes = []
            sceneNotice = "Area changed. Find scenes again to check coverage."
        }
        ogcImagery = saved?.ogc ?? CatalogOgcImageryRequest()
        guard let datasetId else { return }
        describe(datasetId)
    }

    /// The National Map stores the release and elevation metadata together.
    /// Keep editable inputs and the product list while refreshing both.
    func reloadSource(_ id: String) {
        guard id == selectedDatasetId else { return }
        selectSequence &+= 1
        planSequence &+= 1
        confirmedOSMPlan = nil
        descriptor = nil
        planJSON = nil
        isPlanning = true
        describe(id)
    }

    private func describe(_ datasetId: String) {
        let sequence = selectSequence
        let client = client
        track { [weak self] in
            let reply: Result<CatalogDatasetDescriptor, Error>
            do {
                let text = try await Task.detached { try client.catalogDescribe(datasetId: datasetId) }.value
                reply = .success(try CatalogJSON.decode(CatalogDatasetDescriptor.self, from: text))
            } catch { reply = .failure(error) }
            guard let self, sequence == self.selectSequence, self.selectedDatasetId == datasetId else { return }
            self.isPlanning = false
            self.descriptor = nil
            self.planJSON = nil
            self.plan = nil
            self.describeError = nil
            switch reply {
            case .success(let descriptor):
                guard descriptor.id == datasetId else {
                    self.describeError = "The source details no longer match the selection. Choose the source again."
                    self.planError = self.describeError
                    return
                }
                self.descriptor = descriptor
                if let edition = descriptor.naturalEarth {
                    self.earth.theme = edition.theme
                    if edition.theme == "boundaries" { self.earth.boundary = edition.boundary }
                }
            case .failure(let error):
                self.describeError = CatalogText.message(error)
                self.planError = self.describeError
                return
            }
            await self.performPlan()
        }
    }

    /// The sheet edits a draft. Only Review changes the current plan.
    func chooseWater(_ selection: CatalogWaterSelection) {
        if selectedDatasetId == CatalogWater.observations {
            waterSelection = selection
            replan()
        } else if collection == .water && visibleHits.contains(where: { $0.datasetId == CatalogWater.observations }) {
            select(CatalogWater.observations, water: selection)
        } else {
            reviewSavedSource(CatalogWater.observations, water: selection)
        }
    }

    func setOverture(_ options: CatalogOvertureOptions?) {
        guard selectedDatasetId?.hasPrefix("overture.") == true, overture != options else { return }
        overture = options
        replan()
    }

    func chooseArea(_ kind: CatalogAreaKind) {
        guard kind != areaKind else { return }
        waterSelection = nil
        resetSurvey()
        terrainChoice = nil
        terrainCrossing = nil
        areaKind = kind
        search()
        replan()
    }

    /// Current view: a snapshot of what the map shows now, kept until chosen
    /// again; panning later never changes it.
    func chooseCurrentView() {
        resetSurvey()
        let e = document.state.extent
        waterSelection = nil
        terrainChoice = nil
        terrainCrossing = nil
        areaKind = .currentView(extent: CatalogBbox(minX: e.minX, minY: e.minY, maxX: e.maxX, maxY: e.maxY))
        search()
        replan()
    }

    /// A place found by name (#56): its lon/lat bounds as the area, frozen
    /// by the engine with the name. The lookup already happened; planning
    /// sends nothing.
    func choosePlace(_ candidate: PlaceCandidate) {
        chooseArea(.place(name: candidate.title, provider: "apple_maps", bounds: candidate.bounds))
    }

    /// Return from local label review to the dataset whose area picker
    /// opened it. No plan or provider request runs until the user chooses.
    func useOfflineArea(_ area: CatalogAreaKind) {
        guard collection == .placeNames else { return }
        chooseArea(area)
        if let id = placeTargetDatasetId { reviewSavedSource(id) }
        else { browse(.suggested) }
        placeTargetDatasetId = nil
    }

    /// The document moved on: a plan is frozen at a revision, so plan again
    /// (the map extent follows the document; a view snapshot is resent).
    func documentChanged() {
        // Hidden behind the map, the catalog does no work; `activate()`
        // catches up when it is shown again.
        guard isActive else { return }
        if choosingACS { chooseACS(acs.request) }
        let revision = UInt64(clamping: document.state.revision)
        let contextChanged = lastCRS != document.state.crs
            || (areaKind == .mapExtent && lastExtent != document.state.extent)
        lastExtent = document.state.extent
        lastCRS = document.state.crs
        if contextChanged { invalidateAreaChoices() }
        else if let sceneRevision, sceneRevision != document.engine.revision() { invalidateScenes() }
        else if let plan, plan.area.frozenAtRevision == revision { return }
        if !showingLocalCollection, isSearching || page != nil { search() }
        terrainChoice = nil
        replan()
    }

    /// The download limit is part of the engine plan. Picking a comparison
    /// row never starts a job. A date-line crossing remains two distinct Adds.
    func reviewTerrain(_ options: CatalogTerrainOptions, request: CatalogTerrainRequest,
                       datasetId: String, part: Int = 0) {
        guard request == terrainRequest, options.frozenAtRevision == document.engine.revision(),
              options.maxDownloadBytes == request.maxDownloadBytes, options.parts.indices.contains(part),
              let choice = options.choices.first(where: { $0.datasetId == datasetId }), choice.eligible else { return }
        let crossing = options.parts.count > 1 ? areaKind : nil
        select(datasetId)
        if crossing != nil { chooseTypedBounds(options.parts[part]) }
        terrainCrossing = crossing
        terrainChoice = choice
        clip = true
        planSequence &+= 1
        plan = nil; planJSON = nil; planError = nil; addError = nil
        replan()
    }

    var terrainRequest: CatalogTerrainRequest {
        CatalogTerrainRequest(area: areaKind, preferences: terrainPreferences,
                              revision: UInt64(clamping: document.state.revision))
    }

    private func terrainReviewReason(_ plan: CatalogAcquisitionPlan) -> String? {
        guard CatalogTerrainOptions.includes(plan.datasetId) else { return nil }
        guard let choice = terrainChoice, plan.datasetId == choice.datasetId,
              plan.zoom == choice.zoom, plan.clip, clip,
              plan.transfer?.maxDownloadBytes == terrainRequest.maxDownloadBytes else {
            return "Review a resolution and download limit in Compare Elevation."
        }
        return nil
    }

    func replan() {
        guard !restoringInputs, let selectedDatasetId, descriptor?.id == selectedDatasetId else { return }
        confirmedOSMPlan = nil
        if selectedDatasetId == CatalogSwissSurvey.dataset {
            stopSwissSurveySearch()
        }
        // Invalidate authorization synchronously. A second click on Add
        // must not dispatch the previous area's JSON before the task starts.
        planSequence &+= 1
        planJSON = nil
        isPlanning = true
        let sequence = planSequence
        track { [weak self] in
            guard let self, sequence == self.planSequence else { return }
            await self.performPlan()
        }
    }

    private func performPlan() async {
        guard let datasetId = selectedDatasetId else { return }
        planSequence &+= 1
        let sequence = planSequence
        isPlanning = true
        let name = layerName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let isOgcImagery = descriptor?.service?.ogcImagery != nil
        var request = CatalogPlanRequest(datasetId: datasetId, area: areaKind, clip: clip,
                                         layerName: name?.isEmpty == false ? name : nil,
                                         ogcImagery: isOgcImagery && !ogcImagery.isEmpty ? ogcImagery : nil,
                                         areaRule: clip && areaRule == .clip && !CatalogAreaChoices.isRaster(descriptor) ? .clip : nil)
        if datasetId == CatalogWater.observations, let waterSelection {
            request.serviceOptions = CatalogServiceOptions(water: waterSelection)
        } else if CatalogStac.isStac(datasetId) {
            request.serviceOptions = CatalogServiceOptions(imagery: imagery)
        } else if datasetId == CatalogSwissSurvey.dataset {
            request.serviceOptions = CatalogServiceOptions(survey: CatalogSwissSurvey(choice: surveyChoice))
        } else if let overture, datasetId.hasPrefix("overture.") {
            request.serviceOptions = CatalogServiceOptions(overture: overture)
        }
        let client = client
        let engine = document.engine
        let limit = terrainChoice?.datasetId == datasetId ? terrainRequest.maxDownloadBytes : nil
        if limit != nil { request.zoom = terrainChoice?.zoom }
        let reply: Result<(String, CatalogAcquisitionPlan), Error>
        do {
            let json = try CatalogJSON.encodeText(request)
            let text = try await Task.detached {
                if let limit { return try engine.catalogTerrainPlan(requestJson: json, maxDownloadBytes: limit) }
                return try client.catalogPlan(requestJson: json)
            }.value
            reply = .success((text, try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: text)))
        } catch { reply = .failure(error) }
        guard sequence == planSequence, datasetId == selectedDatasetId else { return }
        isPlanning = false
        switch reply {
        case .success(let (text, plan)):
            guard plan.datasetId == datasetId else {
                self.plan = nil
                planJSON = nil
                planError = "The plan describes a different source. Retry the plan."
                return
            }
            self.plan = plan
            planJSON = text
            planError = nil
        case .failure(let error): plan = nil; planJSON = nil; planError = CatalogText.message(error)
        }
    }

    /// Add to Map: the plan the user reviewed, byte for byte, to the single
    /// launcher. Disabled (and a no-op) while `canAdd` is false.
    @discardableResult
    func add(approvedPlan: CatalogAcquisitionPlan? = nil) -> String? {
        guard canAdd, let planJSON, let plan, document.catalogJobs.live == nil else { return nil }
        do {
            let jobID: String
            if let scope = plan.connectionScope, scope.cost == "aws_requester_pays" {
                guard approvedPlan == plan else {
                    addError = "Review the current plan and approve its AWS payer for this Add."
                    return nil
                }
                jobID = try launcher.runApproved(planJson: planJSON, planId: plan.planId, awsPayer: scope.profileId)
            } else {
                guard approvedPlan == nil else { return nil }
                jobID = try launcher.run(planJson: planJSON, planId: plan.planId)
            }
            addError = nil
            registerTransfer(jobID, plan: plan)
            return jobID
        }
        catch { addError = CatalogText.message(error); return nil }
    }

    /// Register exactly the job the launcher returned, including a resumed
    /// or restarted transfer. Neither credentials nor approvals are retained.
    private func registerTransfer(_ jobID: String, plan: CatalogAcquisitionPlan) {
        issuedPlan = nil
        document.catalogJobs.remember(id: jobID, offer: transferOffer(plan))
        document.catalogJobs.rememberLaunch(jobID, plan: plan)
        reviewingJobID = nil
        let inputs = reviewInputs(dataset: plan.datasetId, area: plan.area.reviewArea, jobID: jobID)
        document.studioActivity.remember(.dataset(inputs), for: jobID)
        if let source = workflowSource {
            document.activeChat?.workflowAdded(source.id, proposalID: source.proposalID,
                plan: plan, jobID: jobID, document: document)
        }
    }

    private func reviewInputs(dataset: String?, area: CatalogAreaKind, jobID: String? = nil) -> Review {
        Review(jobID: jobID, dataset: dataset, area: area, name: layerName,
               clip: clip, rule: areaRule, imagery: imagery,
               pendingSceneRevision: needsSceneReview ? sceneRevision : nil, ogc: ogcImagery,
               collection: collection, query: query, category: categoryWords,
               filters: filters, manualCollection: manualCollection,
               terrain: terrainPreferences, earth: earth, overture: overture,
               census: censusRequest, acs: acs.request,
               hydroRegion: hydroRegion, hydroLevel: hydroLevel,
               survey: surveyChoice, water: waterSelection)
    }

    struct Review {
        let jobID: String?
        let dataset: String?
        let area: CatalogAreaKind
        let name: String?
        let clip: Bool
        let rule: CatalogAreaRule
        let imagery: CatalogImageryRequest
        let pendingSceneRevision: UInt64?
        let ogc: CatalogOgcImageryRequest
        let collection: CatalogCollection
        let query: String
        let category: String
        let filters: CatalogSearchFilters
        let manualCollection: Bool
        let terrain: CatalogTerrainPreferences
        let earth: CatalogNaturalEarthIntent
        let overture: CatalogOvertureOptions?
        let census: CatalogCensusRequest
        let acs: CatalogACSRequest
        let hydroRegion: CatalogHydroRegion?
        let hydroLevel: String
        let survey: CatalogSwissChoice
        let water: CatalogWaterSelection?
    }

    /// Return to the original inputs. A fresh inspection is mandatory, and
    /// never sends a request to a provider or automatically presses Add.
    func review(_ inputs: Review) {
        if previousDraft == nil {
            previousDraft = reviewInputs(dataset: selectedDatasetId, area: areaKind)
        }
        applyReview(inputs)
    }

    private(set) var previousDraft: Review?
    private var reviewingJobID: String?

    /// Activity can reopen an earlier attempt for the same dataset. Never
    /// substitute the latest job's progress or Stop button for that attempt.
    var displayedTransfer: StudioTransfer? {
        guard !isPlanning, let plan, plan.datasetId == selectedDatasetId else { return nil }
        let jobs = document.catalogJobs
        let candidate: StudioTransfer?
        if let reviewingJobID {
            candidate = jobs.transfers[reviewingJobID]
        } else {
            candidate = jobs.transfer(for: plan.datasetId)
        }
        guard let transfer = candidate, transfer.plan.datasetId == plan.datasetId,
              transfer.plan.planId == plan.planId ||
              (transfer.record?.state == .completed && StudioTransfer.sameCopy(transfer.plan, plan)) else { return nil }
        return transfer
    }

    var transferPlanChanged: Bool {
        guard !isPlanning, let plan, let reviewingJobID,
              let transfer = document.catalogJobs.transfers[reviewingJobID],
              transfer.plan.datasetId == plan.datasetId, let state = transfer.record?.state,
              state == .cancelled || state == .failed else { return false }
        return transfer.plan.planId != plan.planId
    }

    // A retry has the same plan key but owns a different checkpoint.
    func reviewingOlderAttempt(_ status: CatalogTransferStatus?) -> Bool {
        guard let reviewingJobID, let status, let attempt = status.attempt,
              status.planId == plan?.planId,
              document.catalogJobs.transfers[reviewingJobID]?.plan.planId == status.planId else { return false }
        return reviewingJobID != attempt.jobId
    }

    func restoreDraft() {
        guard let previousDraft else { return }
        self.previousDraft = nil
        applyReview(previousDraft)
    }

    private func applyReview(_ inputs: Review) {
        reviewRequest &+= 1
        restoringInputs = true
        defer { restoringInputs = false }
        resetInterpretation()
        workflowSource = nil
        cancelSceneSearch()
        select(nil)
        collection = inputs.collection
        manualCollection = inputs.manualCollection
        filters = inputs.filters
        hydroRegion = inputs.hydroRegion
        hydroLevel = inputs.hydroLevel
        terrainPreferences = inputs.terrain
        earth = inputs.earth
        query = inputs.query
        categoryWords = inputs.category
        // The area kind is part of the checkpoint key. Reuse it only
        // while the map that supplied the coordinates is still current.
        // Otherwise keep the previous geographic bounds for a fresh plan.
        if let jobID = inputs.jobID, let original = document.catalogJobs.transfers[jobID]?.plan.area,
           original.frozenAtRevision == document.engine.revision(), original.sourceCrs == document.engine.crs() {
            switch original.kind {
            case .mapExtent, .currentView: areaKind = original.kind
            default: areaKind = inputs.area
            }
        } else {
            areaKind = inputs.area
        }
        clip = inputs.clip
        areaRule = inputs.rule
        if choosingACS { chooseACS(inputs.acs) }
        else { select(inputs.dataset, water: inputs.water) }
        reviewingJobID = inputs.jobID
        layerName = inputs.name
        invalidateScenes()
        sceneNotice = nil
        imagery = inputs.imagery
        // Restoring a draft must not approve a cancelled scene refresh.
        sceneRevision = inputs.pendingSceneRevision
        ogcImagery = inputs.ogc
        surveyChoice = inputs.survey
        overture = inputs.overture
        if comparingCensus { reviewCensus(level: inputs.census.level, year: inputs.census.vintage) }
        startSearch()
    }

    @ObservationIgnored private var restoringInputs = false

    /// Resume is a new user action bound to the displayed plan and paused
    /// job. A stale reply must never turn into an ordinary Add.
    @discardableResult
    func resume(_ status: CatalogTransferStatus) -> String? {
        guard canAdd, !reviewingOlderAttempt(status), let planJSON, let plan, let id = status.pausedJob(for: plan.planId),
              document.catalogJobs.live == nil else { return nil }
        do {
            addError = nil
            let jobID = try launcher.resume(planJson: planJSON, priorJobId: id)
            registerTransfer(jobID, plan: plan)
            return jobID
        }
        catch { addError = CatalogText.message(error); return nil }
    }

    /// Only the confirmed paused job can be discarded, even if the plan
    /// remains selected while another attempt finishes.
    @discardableResult
    func restart(_ status: CatalogTransferStatus) -> String? {
        guard canAdd, !reviewingOlderAttempt(status), let planJSON, let plan, let id = status.restartJob(for: plan.planId),
              document.catalogJobs.live == nil else { return nil }
        do {
            addError = nil
            let jobID = try launcher.restart(planJson: planJSON, priorJobId: id)
            registerTransfer(jobID, plan: plan)
            return jobID
        }
        catch { addError = CatalogText.message(error); return nil }
    }

    // MARK: USGS 1 m project selection and seamless coverage

    func showSourceFootprints() {
        searchMetreProduct(CatalogSeamlessTile.dataset, choosing: nil)
    }

    /// Find and Choose are separate authorized searches. Recheck metadata
    /// for the exact chosen id and zone, then preview the returned selection.
    func findSurveys(choosing choice: CatalogSurveyChoice? = nil) {
        searchMetreProduct(CatalogSurveyChoice.dataset, choosing: choice)
    }

    private func searchMetreProduct(_ dataset: String, choosing choice: CatalogSurveyChoice?) {
        guard selectedDatasetId == dataset, !findingSurveys else { return }
        if let choice {
            guard choice.blocker == nil, surveySearch?.surveys?.contains(choice) == true else { return }
        }
        let previous = surveySearch
        let control = ServiceDescribeControl()
        surveyControl = control
        surveyError = nil
        findingSurveys = true
        surveySearch = nil
        let query = CatalogElevationProductQuery(datasetId: dataset, area: areaKind,
                                                 accept: [], projectId: choice?.projectId, utmZone: choice?.utmZone)
        let engine = document.engine
        track { [weak self] in
            let reply: Result<(CatalogElevationProductSearch, CatalogDatasetDescriptor), Error>
            do {
                let json = try CatalogJSON.encodeText(query)
                let (text, details) = try await Task.detached {
                    let text = try engine.catalogQueryElevationProducts(requestJson: json, control: control)
                    return (text, try engine.catalogDescribe(datasetId: query.datasetId))
                }.value
                reply = .success((try CatalogJSON.decode(CatalogElevationProductSearch.self, from: text),
                                  try CatalogJSON.decode(CatalogDatasetDescriptor.self, from: details)))
            } catch { reply = .failure(error) }
            guard let self, !control.isCancelled(), self.surveyControl === control,
                  self.selectedDatasetId == query.datasetId, self.areaKind == query.area else { return }
            self.surveyControl = nil
            self.findingSurveys = false
            switch reply {
            case .success(let (found, descriptor)):
                self.surveySearch = found
                self.descriptor = descriptor
                if let choice, let previous, !found.confirms(choice, from: previous) {
                    self.surveyError = "The survey changed. Review the updated records and choose again."
                }
                await self.performPlan()
            case .failure(let error):
                self.surveyError = CatalogText.message(error)
            }
        }
    }

    func cancelSurveySearch() {
        surveyControl?.cancel()
        surveyControl = nil
        findingSurveys = false
    }

    private func resetSurvey() {
        cancelSurveySearch()
        surveySearch = nil
        surveyError = nil
    }

    // MARK: STAC scenes (#347)

    func stopPixelRead() {
        pixelControl?.cancel()
        pixelControl = nil
        sceneRead = nil
    }

    private func invalidateScenes() {
        sceneRevision = nil
        cancelSceneSearch()
        stopPixelRead()
        scenePreviews.removeAll()
        sceneSearch = nil
        sceneSearchError = nil
        imagery.scenes = []
    }

    func setSceneDates(_ text: String) {
        let dates = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let value = dates.isEmpty ? nil : dates
        guard value != imagery.datetime else { return }
        invalidateScenes()
        imagery.datetime = value
        replan()
    }

    /// One explicit read. Bind the approval to the same search and area
    /// before dispatch and again before applying the response.
    func readScene(_ request: CatalogSceneRead) {
        guard sceneRevision == document.engine.revision(), let search = sceneSearch, search.searchId == request.searchId,
              selectedDatasetId == search.datasetId, areaKind == request.area,
              search.candidates.contains(where: { $0.itemId == request.itemId && $0.problem == nil }),
              sceneRead == nil, !isSearchingScenes else { return }
        let control = ServiceDescribeControl()
        pixelControl = control
        sceneRead = request
        sceneSearchError = nil
        let client = client
        track { [weak self] in
            do {
                let result = try await Task.detached(priority: .userInitiated) {
                    let json = try CatalogJSON.encodeText(request)
                    let text = try client.catalogSceneRead(requestJson: json, control: control)
                    return try CatalogJSON.decode(CatalogSceneReadResult.self, from: text)
                }.value
                guard let self, self.pixelControl === control else { return }
                self.stopPixelRead()
                guard self.sceneRevision == self.document.engine.revision(), self.sceneSearch?.searchId == request.searchId, result.request == request,
                      self.areaKind == request.area else { return }
                if let evidence = result.coverage, var latest = self.sceneSearch,
                   let index = latest.candidates.firstIndex(where: { $0.id == request.itemId }) {
                    latest.candidates[index].coverage = evidence
                    latest.candidates.sort { a, b in
                        let l = a.coverage?.clearPercent ?? -1
                        let r = b.coverage?.clearPercent ?? -1
                        if l != r { return l > r }
                        let ca = a.cloudCover ?? 101, cb = b.cloudCover ?? 101
                        return ca == cb ? a.itemId < b.itemId : ca < cb
                    }
                    self.sceneSearch = latest
                    if self.imagery.scenes.contains(request.itemId) { self.replan() }
                } else if result.previewPng != nil {
                    if self.scenePreviews.count >= 6, let old = self.scenePreviews.keys.sorted().first {
                        self.scenePreviews.removeValue(forKey: old)
                    }
                    self.scenePreviews[request.itemId] = result
                    if self.imagery.scenes.contains(request.itemId) { self.replan() }
                }
            } catch {
                guard let self, self.pixelControl === control else { return }
                self.stopPixelRead()
                self.sceneSearchError = CatalogText.message(error)
            }
        }
    }

    /// Search STAC metadata only on Find Scenes. A later search or Cancel
    /// supersedes this request.
    func findScenes() {
        guard let datasetId = selectedDatasetId, CatalogStac.isStac(datasetId) else { return }
        stopPixelRead()
        sceneControl?.cancel()
        let control = ServiceDescribeControl()
        sceneControl = control
        sceneRevision = document.engine.revision()
        sceneSequence &+= 1
        sceneSearch = nil
        scenePreviews.removeAll()
        sceneNotice = nil
        endReview()
        if needsSceneReview {
            planSequence &+= 1
            plan = nil
            planJSON = nil
            planError = nil
            isPlanning = false
        }
        let sequence = sceneSequence
        isSearchingScenes = true
        sceneSearchError = nil
        let request = CatalogSceneSearchRequest(datasetId: datasetId, area: areaKind,
                                                datetime: imagery.datetime, maxCloud: imagery.maxCloud)
        let client = client
        track { [weak self] in
            let reply: Result<CatalogSceneSearch, Error>
            do {
                let json = try CatalogJSON.encodeText(request)
                let text = try await Task.detached { try client.catalogStacSearch(requestJson: json, control: control) }.value
                reply = .success(try CatalogJSON.decode(CatalogSceneSearch.self, from: text))
            } catch { reply = .failure(error) }
            guard let self, sequence == self.sceneSequence, datasetId == self.selectedDatasetId else { return }
            self.isSearchingScenes = false
            guard self.sceneRevision == self.document.engine.revision() else { self.invalidateScenes(); return }
            switch reply {
            case .success(let search):
                guard search.datasetId == datasetId else {
                    self.sceneSearchError = "The scenes belong to another source. Search again."
                    return
                }
                self.sceneSearch = search
                if !self.imagery.scenes.isEmpty {
                    let usable = Set(search.candidates.lazy.filter { $0.problem == nil }.map(\.itemId))
                    self.imagery.scenes.removeAll { !usable.contains($0) }
                    self.replan()
                }
            case .failure(let error):
                if !control.isCancelled() { self.sceneSearchError = CatalogText.message(error) }
            }
        }
    }

    func cancelSceneSearch() {
        sceneControl?.cancel()
        sceneControl = nil
        sceneSequence &+= 1
        isSearchingScenes = false
    }

    /// Check or uncheck a scene: the mosaic order is the order checked.
    func toggleScene(_ itemId: String) {
        var scenes = imagery.scenes
        if let i = scenes.firstIndex(of: itemId) { scenes.remove(at: i) } else { scenes.append(itemId) }
        setScenes(scenes)
    }

    func setScenes(_ scenes: [String]) {
        guard scenes != imagery.scenes else { return }
        sceneNotice = nil
        imagery.scenes = scenes
        imagery.maxScenes = nil
        replan()
    }

    func setPriority(_ priority: CatalogScenePriority) {
        guard priority != imagery.priority else { return }
        imagery.priority = priority
        replan()
    }

    func setMaxCloud(_ maxCloud: Double?) {
        guard maxCloud != imagery.maxCloud else { return }
        invalidateScenes()
        imagery.maxCloud = maxCloud
        replan()
    }

    func setStretch(_ stretch: CatalogDisplayStretch) {
        guard stretch != imagery.stretch else { return }
        imagery.stretch = stretch
        replan()
    }

    /// A STAC dataset's choices start fresh for each dataset.
    func resetImagery() {
        invalidateScenes()
        sceneNotice = nil
        imagery = CatalogImageryRequest()
    }

    // MARK: swissALTI3D surveys

    func chooseSurvey(_ choice: CatalogSwissChoice) {
        guard selectedDatasetId == CatalogSwissSurvey.dataset else { return }
        surveyChoice = choice
        replan()
    }

    func stopSwissSurveySearch() {
        swissSurveyControl?.cancel()
        swissSurveyControl = nil
        if isFindingSwissSurveys {
            planSequence &+= 1
            isFindingSwissSurveys = false
            isPlanning = false
        }
    }

    /// This is the only action that sends the search area. Routine area,
    /// layer, spacing and year changes always take the offline plan path.
    func findSwissSurveys() {
        guard selectedDatasetId == CatalogSwissSurvey.dataset, clip, !isPlanning else { return }
        let engine = document.engine
        let control = ServiceDescribeControl()
        swissSurveyControl = control
        planSequence &+= 1
        let sequence = planSequence
        let revision = engine.revision()
        let request = CatalogPlanRequest(datasetId: CatalogSwissSurvey.dataset, area: areaKind,
                                         layerName: layerName, serviceOptions: CatalogServiceOptions(
                                            survey: CatalogSwissSurvey(choice: surveyChoice)))
        isFindingSwissSurveys = true
        isPlanning = true
        plan = nil
        planJSON = nil
        planError = nil
        track { [weak self] in
            let reply: Result<(String, CatalogAcquisitionPlan), Error>
            do {
                let json = try CatalogJSON.encodeText(request)
                let text = try await Task.detached { try engine.catalogSwissFind(requestJson: json, control: control) }.value
                reply = .success((text, try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: text)))
            } catch { reply = .failure(error) }
            guard let self, sequence == self.planSequence, self.selectedDatasetId == CatalogSwissSurvey.dataset else { return }
            self.swissSurveyControl = nil
            self.isFindingSwissSurveys = false
            self.isPlanning = false
            guard revision == engine.revision() else { self.replan(); return }
            switch reply {
            case .success(let (json, result)): self.plan = result; self.planJSON = json
            case .failure(let error): self.planError = CatalogText.message(error)
            }
        }
    }

    func reopenSurvey(layer: String) {
        guard selectedDatasetId == CatalogSwissSurvey.dataset else { return }
        do {
            let text = try document.engine.catalogSwissRefresh(layerId: layer)
            let request = try CatalogJSON.decode(CatalogPlanRequest.self, from: text)
            guard let survey = request.serviceOptions?.survey else { return }
            clip = true
            layerName = request.layerName
            chooseArea(request.area)
            chooseSurvey(survey.choice)
        } catch { planError = CatalogText.message(error) }
    }

    // MARK: Tasks

    private func track(_ work: @escaping @MainActor () async -> Void) {
        taskCounter &+= 1
        let key = taskCounter
        inFlight[key] = Task { @MainActor [weak self] in
            await work()
            self?.inFlight[key] = nil
        }
    }

    /// Wait until every inspection started so far has applied its reply.
    func settle() async {
        while let task = inFlight.values.first { await task.value }
        await waitForIndex()
    }
}
