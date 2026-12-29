// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation
import SwiftUI

/// The projection picker's state and its engine calls: the suggestions,
/// the debounced catalog search, the favourites, the Custom tab and the
/// preview of the highlighted CRS. UI state is main-actor; the engine calls
/// that search or render run detached, and previews one at a time, since
/// `previewInCrs` holds the engine lock while it renders.
@MainActor
@Observable
final class ProjectionPickerModel {
    enum Tab: Hashable {
        case browse, custom
    }

    enum Section: String {
        case suggested, favourites, presets, results
    }

    /// One row of the list; `id` is unique across sections, since a CRS can
    /// be both suggested and starred.
    struct Row: Identifiable, Hashable, Sendable {
        var section: Section
        var crs: String
        var name: String
        /// The suggestion's reason, or the catalog entry's code and kind.
        var detail: String
        var deprecated = false
        var area: String?
        var bounds: GeoBounds?

        var id: String { "\(section.rawValue)|\(crs)" }
    }

    enum Preview {
        case loading
        case image(NSImage)
        case failed(String)
    }

    /// Where the Custom tab's CRS comes from: the projection menu and its
    /// fields, or the free-text field.
    enum CustomSource {
        case parameters, text
    }

    static let previewSize = (width: 320, height: 200)

    var tab: Tab {
        didSet {
            if tab == .browse, selectedRow == nil { selection = allRows.first?.id }
            refreshPreview()
        }
    }

    var query = "" {
        didSet { if query != oldValue { scheduleSearch() } }
    }

    private(set) var suggestions: [Row] = []
    private(set) var loadingSuggestions = true
    private(set) var results: [Row] = []
    private(set) var searching = false
    private(set) var favourites: ProjectionFavourites

    /// The highlighted row's id.
    var selection: String? {
        didSet { if selection != oldValue { refreshPreview() } }
    }

    var customProjection: CustomProjection = .laea {
        didSet {
            customSource = .parameters
            refreshPreview()
        }
    }

    private(set) var parameters: ProjectionParameters
    private(set) var customText: String
    private(set) var customSource: CustomSource = .parameters

    /// The map's CRS when the sheet opened, which the list marks.
    let currentCrs: String
    let state: DocumentState?
    let history: DocumentLifecycleControl
    private let revision: UInt64
    private var rejected = false
    var locked = false

    var current: Bool {
        !rejected && !history.isClosed() && (state.map { $0.revision == revision } ?? true)
    }

    var needsHiddenTerrain: Bool {
        guard case .failed(let reason) = preview else { return false }
        return reason.contains("visible terrain requires a prepared Final scene")
    }

    var applyExplanation: String? {
        if !current { return "The map changed. Cancel and reopen Projection to refresh the preview." }
        switch preview {
        case .image: return locked ? "Unlock this document to change its display projection." : nil
        case .loading: return "Waiting for this projection to render…"
        case .failed:
            if needsHiddenTerrain {
                return "Cancel, hide visible terrain in Layers, then reopen Projection."
            }
            return "Correct the definition or choose another projection."
        case .none: return "Select a projection to continue."
        }
    }

    private(set) var preview: Preview?

    @ObservationIgnored private let engine: Engine
    @ObservationIgnored private let onApply: (String) -> Void
    @ObservationIgnored private let defaults: UserDefaults
    /// Catalog entries by CRS, to name and describe favourites and
    /// suggestions; filled as entries are seen or looked up.
    private var catalog: [String: Row] = [:]
    @ObservationIgnored private var previewCache: [Data: Preview] = [:]
    /// The CRS whose preview is rendering, and the one wanted next.
    @ObservationIgnored private var previewInFlight: String?
    @ObservationIgnored private var previewWanted: String?
    @ObservationIgnored private var searchTask: Task<Void, Never>?
    @ObservationIgnored private var parametersEdited = false
    /// The sheet, dismissed by Apply and Cancel.
    @ObservationIgnored weak var host: NSViewController?

    init(engine: Engine, currentCrs: String, viewExtent: ViewExtent, tab: Tab,
         state: DocumentState? = nil, defaults: UserDefaults = .standard, onApply: @escaping (String) -> Void) {
        self.engine = engine
        self.state = state
        history = engine.documentLifecycleControl()
        revision = engine.revision()
        self.currentCrs = currentCrs
        self.tab = tab
        self.defaults = defaults
        self.onApply = onApply
        favourites = ProjectionFavourites.load(from: defaults)
        customText = currentCrs
        let viewBounds = ProjectionGeometry.geoBounds(
            minX: viewExtent.minX, minY: viewExtent.minY, maxX: viewExtent.maxX, maxY: viewExtent.maxY,
            crs: currentCrs)
        parameters = ProjectionParameters.defaults(suggestions: [], bounds: viewBounds)
        loadSuggestions(viewBounds: viewBounds)
        resolveFavourites()
        refreshPreview()
    }

    // MARK: - List

    var favouriteRows: [Row] {
        favourites.crs.map { crs in
            var row = catalog[crs] ?? Row(section: .favourites, crs: crs, name: crs, detail: "")
            row.section = .favourites
            return row
        }
    }

    /// Every row in list order, for ↑/↓.
    var allRows: [Row] { filtering ? results : suggestions + favouriteRows + presetRows }

    var filtering: Bool { !query.trimmingCharacters(in: .whitespaces).isEmpty }
    var presetRows: [Row] {
        MainMenu.projectionPresets.map { preset in
            var row = catalog[preset.crs] ?? Row(section: .presets, crs: preset.crs,
                                                name: preset.title, detail: "Map preset")
            row.section = .presets
            return row
        }
    }

    var selectedRow: Row? {
        guard let selection else { return nil }
        return allRows.first { $0.id == selection }
    }

    func isFavourite(_ crs: String) -> Bool { favourites.contains(crs) }

    /// Star `row`'s CRS, or unstar it; saved at once, so the next session
    /// lists it too.
    func toggleFavourite(_ row: Row) {
        favourites.toggle(row.crs)
        favourites.save(to: defaults)
        if favourites.contains(row.crs), catalog[row.crs] == nil { catalog[row.crs] = row }
        if selectedRow == nil && selection != nil { selection = nil }
    }

    func moveSelection(by step: Int) {
        tab = .browse
        selection = ProjectionListNavigation.move(from: selection, by: step, in: allRows.map(\.id))
    }

    private func loadSuggestions(viewBounds: GeoBounds?) {
        let engine = self.engine
        Task { [weak self] in
            let outcome = await Task.detached(priority: .userInitiated) { () -> Result<[Row], Error> in
                do {
                    let suggested = try engine.suggestCrs()
                    return .success(suggested.map { suggestion in
                        var row = Row(section: .suggested, crs: suggestion.crs, name: suggestion.name,
                                      detail: suggestion.reason)
                        if let entry = Self.catalogEntry(engine: engine, crs: suggestion.crs) {
                            row.area = entry.area
                            row.bounds = entry.bounds
                            row.deprecated = entry.deprecated
                        }
                        return row
                    })
                } catch {
                    return .failure(error)
                }
            }.value
            guard let self else { return }
            loadingSuggestions = false
            guard case let .success(rows) = outcome else { return }
            suggestions = rows
            for row in rows where catalog[row.crs] == nil { catalog[row.crs] = row }
            if !parametersEdited {
                let bounds = viewBounds ?? rows.first?.bounds
                parameters = ProjectionParameters.defaults(suggestions: rows.map(\.crs), bounds: bounds)
                if tab == .custom { refreshPreview() }
            }
            if selection == nil, tab == .browse, !filtering {
                selection = rows.first(where: { $0.crs == currentCrs })?.id ?? rows.first?.id
            }
        }
    }

    private func resolveFavourites() {
        resolve(favourites.crs + MainMenu.projectionPresets.map(\.crs))
    }

    /// Look the auth codes among `crss` up in the catalog, so their rows
    /// show a name, kind and area.
    private func resolve(_ crss: [String]) {
        let codes = crss.filter(ProjectionGeometry.isAuthorityCode)
        guard !codes.isEmpty else { return }
        let engine = self.engine
        Task { [weak self] in
            let rows = await Task.detached(priority: .userInitiated) {
                codes.compactMap { Self.catalogEntry(engine: engine, crs: $0) }
            }.value
            guard let self else { return }
            for row in rows { catalog[row.crs] = row }
        }
    }

    /// The catalog entry spelled exactly `crs`, as a row; `nil` for a PROJ
    /// string or WKT. Off the main actor.
    private nonisolated static func catalogEntry(engine: Engine, crs: String) -> Row? {
        guard ProjectionGeometry.isAuthorityCode(crs),
              let entry = engine.searchCrs(query: crs, limit: 1).first,
              entry.crs.caseInsensitiveCompare(crs) == .orderedSame
        else { return nil }
        return row(entry, section: .results)
    }

    private nonisolated static func row(_ entry: CrsEntry, section: Section) -> Row {
        Row(section: section, crs: entry.crs, name: entry.name,
            detail: "\(entry.crs) · \(entry.kind)",
            deprecated: entry.deprecated, area: entry.area,
            bounds: entry.bounds.map { GeoBounds(west: $0.west, south: $0.south, east: $0.east, north: $0.north) })
    }

    /// Search the catalog 150 ms after the last keystroke, off the main
    /// actor; a newer query cancels an older one.
    private func scheduleSearch() {
        searchTask?.cancel()
        results = []
        selection = nil
        let query = self.query.trimmingCharacters(in: .whitespaces)
        guard !query.isEmpty else {
            searching = false
            if tab == .browse { selection = suggestions.first(where: { $0.crs == currentCrs })?.id ?? suggestions.first?.id }
            return
        }
        searching = true
        let engine = self.engine
        searchTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(150))
            guard !Task.isCancelled else { return }
            let rows = await Task.detached(priority: .userInitiated) {
                engine.searchCrs(query: query, limit: 50).map { Self.row($0, section: .results) }
            }.value
            guard !Task.isCancelled, let self else { return }
            searching = false
            results = rows
            for row in rows where catalog[row.crs] == nil { catalog[row.crs] = row }
            if tab == .browse { selection = rows.first?.id }
        }
    }

    // MARK: - Custom

    func parameter(_ keyPath: WritableKeyPath<ProjectionParameters, String>) -> Binding<String> {
        Binding(
            get: { self.parameters[keyPath: keyPath] },
            set: { value in
                guard value != self.parameters[keyPath: keyPath] else { return }
                self.parameters[keyPath: keyPath] = value
                self.parametersEdited = true
                self.customSource = .parameters
                self.refreshPreview()
            })
    }

    var customTextBinding: Binding<String> {
        Binding(
            get: { self.customText },
            set: { value in
                guard !value.utf8.elementsEqual(self.customText.utf8) else { return }
                self.customText = value
                self.customSource = .text
                self.refreshPreview()
            })
    }

    /// The PROJ string the projection menu and its fields build.
    var builtProjString: Result<String, ParameterError> {
        parameters.projString(for: customProjection)
    }

    // MARK: - Candidate and preview

    /// What Apply hands the engine, or why there is nothing to apply.
    var candidate: Result<String, ParameterError> {
        switch tab {
        case .browse:
            guard let row = selectedRow else { return .failure(ParameterError(message: "Choose a projection.")) }
            return .success(row.crs)
        case .custom:
            switch customSource {
            case .parameters:
                return builtProjString
            case .text:
                let text = customText.trimmingCharacters(in: .whitespacesAndNewlines)
                return text.isEmpty
                    ? .failure(ParameterError(message: "Enter a code, a PROJ string or WKT."))
                    : .success(text)
            }
        }
    }

    var canApply: Bool {
        guard !locked, current, case .image = preview, case let .success(crs) = candidate,
              let wanted = previewWanted else { return false }
        return crs.utf8.elementsEqual(wanted.utf8)
    }

    func apply() {
        guard canApply, case let .success(crs) = candidate else { return }
        guard history.incarnationId() == engine.documentLifecycleControl().incarnationId(),
              revision == engine.revision() else { rejected = true; return }
        host?.dismiss(nil)
        onApply(crs)
    }

    func cancel() {
        host?.dismiss(nil)
    }

    /// Show the candidate's preview: cached, or rendered after the one in
    /// flight, so a quick walk down the list renders only where it stops.
    private func refreshPreview() {
        switch candidate {
        case let .failure(problem):
            previewWanted = nil
            preview = tab == .custom ? .failed(problem.message) : nil
        case let .success(crs):
            previewWanted = crs
            if let cached = previewCache[Data(crs.utf8)] {
                preview = cached
            } else {
                preview = .loading
                if previewInFlight == nil { renderPreview(crs) }
            }
        }
    }

    private func renderPreview(_ crs: String) {
        previewInFlight = crs
        let engine = self.engine
        let size = Self.previewSize
        Task { [weak self] in
            let outcome = await Task.detached(priority: .userInitiated) { () -> Result<Data, Error> in
                Result { try engine.previewInCrs(crs: crs, width: UInt32(size.width), height: UInt32(size.height)) }
            }.value
            guard let self else { return }
            let result: Preview = switch outcome {
            case let .success(data):
                NSImage(data: data).map(Preview.image) ?? .failed("The preview couldn’t be read.")
            case let .failure(error):
                .failed(Self.message(error))
            }
            if previewCache.count >= 16 { previewCache.removeAll(keepingCapacity: true) }
            previewCache[Data(crs.utf8)] = result
            previewInFlight = nil
            guard let wanted = previewWanted else { return }
            if wanted.utf8.elementsEqual(crs.utf8) {
                preview = result
            } else if let cached = previewCache[Data(wanted.utf8)] {
                preview = cached
            } else {
                renderPreview(wanted)
            }
        }
    }

    private nonisolated static func message(_ error: Error) -> String {
        if case let EngineError.Failed(text) = error { text } else { error.localizedDescription }
    }
}
