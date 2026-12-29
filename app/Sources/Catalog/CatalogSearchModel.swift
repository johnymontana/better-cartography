// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// A collection in the catalog sidebar: a client-side filter over the
/// engine's search page, never a ranking of its own.
enum CatalogCollection: Hashable, Sendable {
    case suggested
    case overture(product: String)
    case naturalEarth
    case elevation
    /// STAC imagery (#347): the bundled Earth Search collections (#835) and
    /// any STAC collection described in this window.
    case imagery
    case projectFolder
    /// Datasets of the services described in this window (#349).
    case services

    var title: String {
        switch self {
        case .suggested: "Suggested for This Map"
        case .overture(let product): "Overture · \(product.replacingOccurrences(of: "_", with: " ").capitalized)"
        case .naturalEarth: "Natural Earth"
        case .elevation: "Elevation"
        case .imagery: "Imagery"
        case .projectFolder: "Project Folder"
        case .services: "Connected Services"
        }
    }

    /// Whether `hit` belongs here. Suggested is the page as the engine
    /// ordered it; the project folder lists no catalog dataset (board 17).
    func contains(_ hit: CatalogSearchHit) -> Bool {
        switch self {
        case .suggested: true
        case .overture(let product): hit.datasetId == "overture.\(product)"
        case .naturalEarth: hit.datasetId.hasPrefix("natural-earth.")
        // STAC imagery (#347) is raster too, but it is not elevation.
        case .elevation: hit.geometry.isRaster && !CatalogStac.isStac(hit.datasetId)
        case .imagery: CatalogStac.isStac(hit.datasetId)
        case .projectFolder: false
        case .services: ["wfs.", "ogc-features.", "wms.", "wmts."].contains { hit.datasetId.hasPrefix($0) }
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
    let document: MapDocument
    @ObservationIgnored private let client: any CatalogEngineClient
    @ObservationIgnored var workflowSource: (id: UUID, proposalID: String)?
    @ObservationIgnored private let launcher: any CatalogAcquisitionLauncher

    var query = ""
    /// Extra words from the category chip, appended to the search text.
    var categoryWords = ""
    var collection: CatalogCollection = .suggested
    var selectedDatasetId: String?
    private(set) var areaKind: CatalogAreaKind = .mapExtent {
        didSet { if areaKind != oldValue { invalidateAreaChoices() } }
    }
    var clip = true { didSet { if clip != oldValue { replan() } } }
    /// With clip: intersect or cut (#778); each change plans again.
    var areaRule: CatalogAreaRule = .intersect { didSet { if areaRule != oldValue { replan() } } }
    var layerName: String? { didSet { if layerName != oldValue { replan() } } }
    /// A STAC dataset's imagery (#347): sent with every plan of one.
    private(set) var imagery = CatalogImageryRequest()
    /// The latest scene search, after the user clicked Find Scenes….
    private(set) var sceneSearch: CatalogSceneSearch?
    private(set) var sceneSearchError: String?
    private(set) var isSearchingScenes = false
    @ObservationIgnored private var sceneControl: ServiceDescribeControl?
    @ObservationIgnored private var sceneSequence: UInt64 = 0
    /// Per-document, keyed by engine identity, never by display title.
    private struct ProductInputs {
        let name: String?
        let imagery: CatalogImageryRequest
        let ogc: CatalogOgcImageryRequest
        let search: CatalogSceneSearch?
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
        invalidateScenes()
        if !imagery.scenes.isEmpty {
            imagery.scenes = []
            sceneNotice = "Area changed. Find scenes again to check coverage."
        }
    }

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

    init(document: MapDocument, client: any CatalogEngineClient, launcher: any CatalogAcquisitionLauncher) {
        self.document = document; self.client = client; self.launcher = launcher
        lastExtent = document.state.extent
        lastCRS = document.state.crs
    }

    // MARK: Derived presentation

    /// The page's hits in the chosen collection, in the engine's order.
    var visibleHits: [CatalogSearchHit] { (page?.hits ?? []).filter(collection.contains) }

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
    func servicesDescribed(kind: String? = nil) {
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
        // STAC collections (#347) record theirs too; one this build cannot
        // add (#835, Landsat) is not offered it.
        guard let id = selectedDatasetId,
              ["wfs.", "ogc-features.", "wms.", "wmts.", "stac."].contains(where: { id.hasPrefix($0) }),
              descriptor?.unavailable == nil,
              let plan else { return false }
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
                              permitsStorage: Bool = false) async -> String? {
        guard let datasetId = selectedDatasetId else { return "Choose a dataset first." }
        let client = client
        do {
            let request = ServiceLicenceRequest(datasetId: datasetId, name: name, attribution: attribution, url: url,
                                                permitsStorage: permitsStorage)
            let json = try CatalogJSON.encodeText(request)
            _ = try await Task.detached { try client.catalogSetServiceLicence(requestJson: json) }.value
        } catch { return CatalogText.message(error) }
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
            let all: [CatalogCollection] = [.suggested, .naturalEarth, .elevation, .imagery, .projectFolder, .services]
                + overtureProducts.map { .overture(product: $0.product) }
            let match = all.first { $0.title.localizedCaseInsensitiveCompare(value) == .orderedSame }
            if match == .projectFolder { browse(.projectFolder) }
            else if value.isEmpty { collection = .suggested }
            else if let match { collection = match }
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

    var reviewingTransfer: StudioTransferOffer?
    private(set) var reviewRequest = 0
    private var issuedPlan: (id: UUID, sequence: UInt64, document: String, revision: Int)?

    func offer() -> StudioTransferOffer? {
        guard canAdd, let plan else { return nil }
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

    var canAdd: Bool {
        guard collection != .projectFolder, !document.isLocked, !needsProductReview,
              let plan, plan.datasetId == selectedDatasetId, planJSON != nil,
              planError == nil, !isPlanning, plan.acquirable, plan.blockers.isEmpty else { return false }
        return launcher.availability == .available && transferNotice == nil
    }

    /// Why Add is disabled: the plan's refusal, its first blocker, or this
    /// build's missing acquisition job; `nil` when Add is enabled or nothing
    /// is selected.
    var addDisabledReason: String? {
        if document.isLocked { return "Unlock this map before adding data." }
        if isPlanning { return "Updating the plan for your inputs…" }
        if let planError { return planError }
        if needsProductReview { return "Find products and resolve conflicts before adding this release." }
        guard let plan else { return nil }
        if let blocker = plan.blockers.first { return blocker.reason }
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

    /// Browse a new provider collection without earlier search filters.
    /// Project Folder can restore the previous collection with its inputs.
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
        self.collection = collection
        query = ""; categoryWords = ""
        resetInterpretation()
        let selection = selectSequence
        searchSequence &+= 1
        let request = searchSequence
        track { [weak self] in
            guard let self, await self.performSearch(request), self.collection == collection,
                  self.selectSequence == selection, self.searchError == nil,
                  let first = self.visibleHits.first else { return }
            self.select(first.datasetId)
        }
    }

    func search() {
        searchSequence &+= 1
        let sequence = searchSequence
        track { [weak self] in _ = await self?.performSearch(sequence) }
    }

    /// Fill `index` from its own search with no words and no area, once.
    /// It is not tied to the search sequence: a query submitted in the same
    /// turn as the first search (⌘K "Find …", #777) supersedes that search,
    /// and the index must not depend on it. A failed load is retried next time.
    func loadIndex() {
        guard index.isEmpty, indexLoad == nil else { return }
        let client = client
        indexLoad = Task { @MainActor [weak self] in
            let request = CatalogSearchRequest(text: "", area: nil, limit: 50, offset: 0)
            let page: CatalogSearchPage? = await {
                guard let json = try? CatalogJSON.encodeText(request),
                      let text = try? await Task.detached(operation: { try client.catalogSearch(requestJson: json) }).value
                else { return nil }
                return try? CatalogJSON.decode(CatalogSearchPage.self, from: text)
            }()
            guard let self else { return }
            if let page, self.index.isEmpty { self.index = page.hits }
            self.indexLoad = nil
        }
    }

    /// The index load in flight, if any.
    func waitForIndex() async { await indexLoad?.value }

    /// Search with the current words and area; `true` when this search's
    /// reply was applied (no newer search started meanwhile).
    private func performSearch(_ sequence: UInt64) async -> Bool {
        guard sequence == searchSequence else { return false }
        let words = [searchText, categoryWords].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }.joined(separator: " ")
        let request = CatalogSearchRequest(text: words, area: areaKind, limit: 50, offset: 0)
        let client = client
        let reply: Result<String, Error>
        do {
            let json = try CatalogJSON.encodeText(request)
            reply = .success(try await Task.detached { try client.catalogSearch(requestJson: json) }.value)
        } catch { reply = .failure(error) }
        guard sequence == searchSequence else { return false }
        switch reply.flatMap({ text in Result { try CatalogJSON.decode(CatalogSearchPage.self, from: text) } }) {
        case .success(let page):
            self.page = page; searchError = nil
            if page.text.isEmpty && index.isEmpty { index = page.hits }
        case .failure(let error):
            searchError = CatalogText.message(error)
        }
        return true
    }

    /// Select a dataset: describe it, then plan it for the chosen area.
    func select(_ datasetId: String?) {
        if datasetId == selectedDatasetId, descriptor?.id == datasetId {
            if planError != nil && !isPlanning { replan() }
            return
        }
        if let previous = selectedDatasetId {
            choices[previous] = ProductInputs(name: layerName, imagery: imagery, ogc: ogcImagery,
                                              search: sceneSearch, areaVersion: areaVersion)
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
        if saved?.areaVersion == areaVersion {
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
            case .failure(let error):
                self.describeError = CatalogText.message(error)
                self.planError = self.describeError
                return
            }
            await self.performPlan()
        }
    }

    func chooseArea(_ kind: CatalogAreaKind) {
        guard kind != areaKind else { return }
        areaKind = kind
        search()
        replan()
    }

    /// Current view: a snapshot of what the map shows now, kept until chosen
    /// again; panning later never changes it.
    func chooseCurrentView() {
        let e = document.state.extent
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

    /// The document moved on: a plan is frozen at a revision, so plan again
    /// (the map extent follows the document; a view snapshot is resent).
    func documentChanged() {
        // Hidden behind the map, the catalog does no work; `activate()`
        // catches up when it is shown again.
        guard isActive else { return }
        let revision = UInt64(clamping: document.state.revision)
        let contextChanged = lastCRS != document.state.crs
            || (areaKind == .mapExtent && lastExtent != document.state.extent)
        lastExtent = document.state.extent
        lastCRS = document.state.crs
        if contextChanged { invalidateAreaChoices() }
        else if let plan, plan.area.frozenAtRevision == revision { return }
        if page != nil { search() }
        replan()
    }

    func replan() {
        guard !restoringInputs, let selectedDatasetId, descriptor?.id == selectedDatasetId else { return }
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
        if CatalogStac.isStac(datasetId) {
            request.serviceOptions = CatalogServiceOptions(imagery: imagery)
        }
        let client = client
        let reply: Result<(String, CatalogAcquisitionPlan), Error>
        do {
            let json = try CatalogJSON.encodeText(request)
            let text = try await Task.detached { try client.catalogPlan(requestJson: json) }.value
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
    func add() -> String? {
        guard canAdd, let planJSON, let plan else { return nil }
        do {
            addError = nil
            let id = try launcher.run(planJson: planJSON, planId: plan.planId)
            issuedPlan = nil
            document.catalogJobs.remember(id: id, offer: transferOffer(plan))
            let inputs = Review(dataset: plan.datasetId, area: plan.area.reviewArea, name: layerName,
                                clip: clip, rule: areaRule, imagery: imagery, ogc: ogcImagery,
                                collection: collection, query: query, category: categoryWords)
            document.studioActivity.remember(.dataset(inputs), for: id)
            if let source = workflowSource {
                document.activeChat?.workflowAdded(source.id, proposalID: source.proposalID,
                    plan: plan, jobID: id, document: document)
            }
            return id
        }
        catch { addError = CatalogText.message(error); return nil }
    }

    struct Review {
        let dataset: String?
        let area: CatalogAreaKind
        let name: String?
        let clip: Bool
        let rule: CatalogAreaRule
        let imagery: CatalogImageryRequest
        let ogc: CatalogOgcImageryRequest
        let collection: CatalogCollection
        let query: String
        let category: String
    }

    /// Return to the original inputs. A fresh inspection is mandatory, and
    /// never sends a request to a provider or automatically presses Add.
    func review(_ inputs: Review) {
        if previousDraft == nil {
            previousDraft = Review(dataset: selectedDatasetId, area: areaKind, name: layerName,
                                   clip: clip, rule: areaRule, imagery: imagery, ogc: ogcImagery,
                                   collection: collection, query: query, category: categoryWords)
        }
        applyReview(inputs)
    }

    private(set) var previousDraft: Review?

    func restoreDraft() {
        guard let previousDraft else { return }
        self.previousDraft = nil
        applyReview(previousDraft)
    }

    private func applyReview(_ inputs: Review) {
        reviewRequest &+= 1
        cancelSceneSearch()
        select(nil)
        collection = inputs.collection
        query = inputs.query
        categoryWords = inputs.category
        areaKind = inputs.area
        clip = inputs.clip
        areaRule = inputs.rule
        search()
        select(inputs.dataset)
        restoringInputs = true
        layerName = inputs.name
        invalidateScenes()
        sceneNotice = nil
        imagery = inputs.imagery
        ogcImagery = inputs.ogc
        restoringInputs = false
    }

    @ObservationIgnored private var restoringInputs = false

    // MARK: STAC scenes (#347)

    /// Find Scenes…: the one call that searches the STAC API, off the main
    /// actor; a later click or Cancel supersedes it.
    func findScenes() {
        guard let datasetId = selectedDatasetId, CatalogStac.isStac(datasetId) else { return }
        sceneControl?.cancel()
        let control = ServiceDescribeControl()
        sceneControl = control
        sceneSequence &+= 1
        let sequence = sceneSequence
        sceneSearch = nil
        sceneNotice = nil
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
            switch reply {
            case .success(let search):
                guard search.datasetId == datasetId else {
                    self.sceneSearchError = "The scenes belong to another source. Search again."
                    return
                }
                self.sceneSearch = search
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
        imagery = CatalogImageryRequest()
    }

    /// Drop candidates for a superseded query, keeping explicit scene pins.
    private func invalidateScenes() {
        cancelSceneSearch()
        sceneSearch = nil
        sceneSearchError = nil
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
        await waitForIndex()
        while let task = inFlight.values.first { await task.value }
    }
}
