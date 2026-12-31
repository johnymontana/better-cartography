// Better Cartography — proprietary, see app/LICENSE.
import struct CartoAgent.PhaseRouter
import Foundation
import FoundationModels
import Observation
import Synchronization
import SwiftUI

// #777, board 04 callouts 2–3 (design/native-v0.2/boards/04-catalog.jpg),
// CAT-01 and COLLAB-002: a sentence typed in the catalog search becomes the
// editable chips (data, category, area, release) and the interpretation is
// shown, never hidden. The selected local model fills a structured reply
// (`CatalogQueryModelReply`); Swift validates it and maps it onto the chips
// the user already edits. Without a model, or when it fails, the keyword
// interpreter below fills the same chips. Nothing here sends anything: the
// collection is resolved through the engine's offline descriptor search, and
// a named place is only ever looked up when the user clicks Area › Place….

/// Who filled an interpretation.
enum CatalogInterpretationSource: String, Codable, Sendable { case model, keywords }

/// The area a sentence asks for. Only kinds the app can build from local
/// state map onto the area chip; a place name is never looked up
/// automatically, and the model never supplies coordinates.
enum CatalogAreaHint: Equatable, Sendable {
    case none, mapExtent, currentView
    case routeCorridor(distanceM: Double)
    case selectedPolygon
    case place(name: String)            // never looked up automatically
}

/// A query understood as chips: the contract #362 reuses for the
/// assistant's catalog plan ("Open in Catalog" calls `applyInterpretation`).
struct CatalogQueryInterpretation: Equatable, Sendable {
    var query: String                   // the user's sentence, verbatim
    var source: CatalogInterpretationSource
    var dataTerms: [String]             // lowercased, deduped, ≤6
    var categories: [String]            // ≤8, become CatalogSearchModel.categoryWords (space-joined)
    var area: CatalogAreaHint
    var releaseHint: String?            // "latest" or a version-like token; never changes the pinned release
    var unresolved: [String]            // human-readable reasons, e.g. "Route corridor needs one selected line"
    // Ranking uses the first subject. Keep the order of the accepted words
    // even when the data and category chips display them separately.
    var keywordOrder: [String] = []

    static let maxDataTerms = 6
    static let maxCategories = 8
    static let termLength = 1...40
    static let corridorRange: ClosedRange<Double> = 10...50_000
    /// A reply longer than this is not a filter list; it falls back.
    static let maxReplyJSONLength = 4096
    static let areaNames = ["none", "map_extent", "current_view", "route_corridor", "selected_polygon", "place"]

    /// Whether it says nothing the chips could show.
    var isEmpty: Bool { dataTerms.isEmpty && categories.isEmpty && area == .none && releaseHint == nil }

    /// The model's reply checked word by word: terms are lowercased, trimmed
    /// and deduped, and kept only when they are 1–40 letters, digits, spaces,
    /// `_` or `-`; the area must be one of `areaNames`; a corridor distance is
    /// clamped to 10…50 000 m; a release is `latest` or a short version token.
    /// `nil` (use the keyword interpretation) for an unknown area, a place
    /// without a usable name, or a reply that says nothing.
    static func validated(reply: CatalogQueryModelReply, query: String) -> CatalogQueryInterpretation? {
        let area: CatalogAreaHint
        switch reply.area {
        case "none": area = .none
        case "map_extent": area = .mapExtent
        case "current_view": area = .currentView
        case "route_corridor": area = .routeCorridor(distanceM: corridor(reply.corridorM))
        case "selected_polygon": area = .selectedPolygon
        case "place":
            guard let name = placeName(reply.placeName) else { return nil }
            area = .place(name: name)
        default: return nil
        }
        let interpretation = CatalogQueryInterpretation(
            query: query, source: .model,
            dataTerms: terms(reply.dataTerms, limit: maxDataTerms),
            categories: terms(reply.categories, limit: maxCategories),
            area: area, releaseHint: release(reply.release), unresolved: [])
        return interpretation.isEmpty ? nil : interpretation
    }

    /// The model's structured output as JSON text (camelCase keys, as
    /// FoundationModels emits them). `nil` = use keywords.
    static func fromModelJSON(_ json: String, query: String) -> CatalogQueryInterpretation? {
        guard json.utf8.count <= maxReplyJSONLength,
              let reply = try? JSONDecoder().decode(CatalogQueryModelReply.self, from: Data(json.utf8)) else { return nil }
        return validated(reply: reply, query: query)
    }

    // MARK: Validation

    private static let termCharacters = CharacterSet.letters.union(.decimalDigits).union(CharacterSet(charactersIn: " _-"))

    /// One term, or `nil` when it is not a short plain word or phrase.
    static func term(_ raw: String) -> String? {
        let words = raw.lowercased().split(whereSeparator: \.isWhitespace)
        let value = words.joined(separator: " ")
        guard termLength.contains(value.count), value.unicodeScalars.allSatisfy(termCharacters.contains) else { return nil }
        return value
    }

    static func terms(_ raw: [String], limit: Int) -> [String] {
        var kept: [String] = []
        for candidate in raw {
            guard kept.count < limit else { break }
            if let value = term(candidate), !kept.contains(value) { kept.append(value) }
        }
        return kept
    }

    static func corridor(_ metres: Double?) -> Double {
        guard let metres, metres.isFinite else { return CatalogAreaChoices.defaultDistanceM }
        return min(max(metres, corridorRange.lowerBound), corridorRange.upperBound)
    }

    private static let releaseCharacters = CharacterSet(charactersIn: "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz.-")

    static func release(_ raw: String?) -> String? {
        guard let value = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else { return nil }
        if value.lowercased() == "latest" { return "latest" }
        guard value.count <= 20, value.unicodeScalars.allSatisfy(releaseCharacters.contains),
              value.contains(where: \.isNumber) else { return nil }
        return value
    }

    private static func placeName(_ raw: String?) -> String? {
        guard let value = raw?.split(whereSeparator: \.isWhitespace).joined(separator: " "),
              (1...80).contains(value.count),
              !value.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else { return nil }
        return value
    }
}

/// What the local model fills for a catalog sentence. Swift validates every
/// field (`CatalogQueryInterpretation.validated`); nothing in it is trusted.
@Generable
struct CatalogQueryModelReply: Codable, Equatable, Sendable {
    @Guide(description: "At most 6 short lowercase words naming the kind of data, such as places, buildings, roads, rivers or elevation")
    var dataTerms: [String]
    @Guide(description: "At most 8 short lowercase words for the kinds of features wanted, such as huts, viewpoints or water")
    var categories: [String]
    @Guide(description: "The area the sentence asks for", .anyOf(["none", "map_extent", "current_view", "route_corridor", "selected_polygon", "place"]))
    var area: String
    @Guide(description: "Only when area is place: the place name as written in the sentence")
    var placeName: String?
    @Guide(description: "Only when area is route_corridor and the sentence gives a distance: metres")
    var corridorM: Double?
    @Guide(description: "Only when the sentence asks for a data release: latest, or the version as written")
    var release: String?
}

// MARK: Keywords

/// The interpretation without a model: deterministic, from the words alone.
/// Area phrases ("along the route", "in the current view", "for this map",
/// "the selected polygon") pick an area hint, "latest release" or
/// "release 2026-09-17.0" a release hint; words that name a catalog
/// collection become data terms and the other content words categories.
enum CatalogKeywordInterpreter {
    /// Words that name a collection of the sidebar rather than a feature kind.
    static let collectionWords: Set<String> = [
        "place", "places", "poi", "pois", "building", "buildings", "transportation", "landcover",
        "division", "divisions", "address", "addresses", "elevation", "dem", "dems", "terrain",
    ]
    static let stopWords: Set<String> = [
        "a", "an", "the", "and", "or", "of", "for", "in", "on", "with", "to", "from", "at", "by", "into", "inside",
        "within", "over", "across", "along", "near", "around", "this", "that", "these", "those", "my", "our", "your",
        "all", "any", "some", "every", "only", "also", "plus", "is", "are", "be", "there", "where", "which", "what",
        "show", "find", "add", "get", "give", "list", "want", "need", "please", "me", "i", "we", "us",
        "data", "dataset", "datasets", "layer", "layers", "source", "sources", "feature", "features", "map", "maps",
    ]

    static func interpret(_ query: String) -> CatalogQueryInterpretation {
        // An edition next to an underscore must not absorb the dataset
        // word. Preserve ordinary underscored terms in other queries.
        let splitEdition = query.contains("_") && !editions(in: query).isEmpty
        let words = tokens(splitEdition ? query.replacingOccurrences(of: "_", with: " ") : query)
        var used = Set<Int>()
        func mark(_ indices: [Int]) { used.formUnion(indices) }
        func indices(_ names: Set<String>) -> [Int] { words.indices.filter { names.contains(words[$0]) } }

        // Release: "latest release", "release 2026-09-17.0", "2026-09-17.0 release".
        var release: String?
        for (i, word) in words.enumerated() {
            if word == "latest" || word == "newest" { release = "latest"; mark([i]) }
            if word == "release" || word == "version" {
                mark([i])
                if release == nil, i + 1 < words.count, let token = CatalogQueryInterpretation.release(words[i + 1]),
                   token != "latest" { release = token; mark([i + 1]) }
                else if release == nil, i > 0, let token = CatalogQueryInterpretation.release(words[i - 1]),
                        token != "latest" { release = token; mark([i - 1]) }
            }
        }

        // Area phrases, most specific first; each phrase's words are consumed.
        var area = CatalogAreaHint.none
        let has = { (word: String) in words.contains(word) }
        if has("route") || has("corridor") {
            let (distance, distanceWords) = corridorDistance(words)
            area = .routeCorridor(distanceM: CatalogQueryInterpretation.corridor(distance))
            mark(indices(["route", "corridor", "along"]) + distanceWords)
        }
        if has("selection") || (has("selected") && (has("polygon") || has("area") || has("shape"))) {
            if area == .none { area = .selectedPolygon }
            mark(indices(["selection", "selected", "polygon", "shape", "area"]))
        }
        if has("visible") || (has("view") && (has("current") || has("this") || has("the"))) {
            if area == .none { area = .currentView }
            mark(indices(["current", "view", "visible"]))
        }
        if has("extent") || (has("map") && (has("this") || has("the") || has("whole") || has("my"))) {
            if area == .none { area = .mapExtent }
            mark(indices(["map", "extent", "whole"]))
        }

        var dataTerms: [String] = [], categories: [String] = [], ordered: [String] = []
        var conjunction: String?
        func keep(_ raw: String, in chip: inout [String], limit: Int) {
            guard chip.count < limit, let term = CatalogQueryInterpretation.term(raw),
                  !chip.contains(term) else { return }
            chip.append(term)
            if let conjunction, !ordered.isEmpty { ordered.append(conjunction) }
            conjunction = nil
            ordered.append(term)
        }
        var i = 0
        while i < words.count {
            defer { i += 1 }
            let word = words[i]
            // A conjunction signals a compound query to the engine. It
            // contributes no category and never becomes a chip itself.
            if word == "and" || word == "or" { conjunction = word; continue }
            guard !used.contains(i), !stopWords.contains(word) else { continue }
            if word.allSatisfy(\.isNumber), i + 1 < words.count,
               ["m", "metre", "metres", "meter", "meters"].contains(words[i + 1]) {
                keep(word + "m", in: &categories, limit: CatalogQueryInterpretation.maxCategories)
                i += 1
                continue
            }
            guard word.contains(where: \.isLetter) else { continue }
            if word == "natural", i + 1 < words.count, words[i + 1] == "earth" {
                keep("natural earth", in: &dataTerms, limit: CatalogQueryInterpretation.maxDataTerms)
                i += 1
            } else if collectionWords.contains(word) {
                keep(word, in: &dataTerms, limit: CatalogQueryInterpretation.maxDataTerms)
            } else {
                keep(word, in: &categories, limit: CatalogQueryInterpretation.maxCategories)
            }
        }
        return CatalogQueryInterpretation(
            query: query, source: .keywords, dataTerms: dataTerms, categories: categories,
            area: area, releaseHint: release, unresolved: [], keywordOrder: ordered)
    }

    /// Match the literal boundaries used by OvertureReleaseReview.query_parts.
    /// Only the engine decides whether an edition has been retired.
    static func editions(in text: String) -> [String] {
        text.split { !($0.isLetter || $0.isNumber || $0 == "-" || $0 == ".") }
            .compactMap { token in
                var word = token
                while word.last == "." { word = word.dropLast() }
                guard word.wholeMatch(of: #/[0-9]{4}-[0-9]{2}-[0-9]{2}\.[0-9]+/#) != nil else { return nil }
                return String(word)
            }
    }

    /// Lowercased words; a version keeps its dots and dashes
    /// (`2026-09-17.0`), a sentence's final full stop is dropped.
    static func tokens(_ text: String) -> [String] {
        text.lowercased()
            .split { !($0.isLetter || $0.isNumber || $0 == "-" || $0 == "." || $0 == "_") }
            .map { $0.trimmingCharacters(in: CharacterSet(charactersIn: ".-_")) }
            .filter { !$0.isEmpty }
    }

    /// "500 m", "1.5 km", "200m": metres and the words it used.
    private static func corridorDistance(_ words: [String]) -> (Double?, [Int]) {
        let units: [String: Double] = ["m": 1, "metre": 1, "metres": 1, "meter": 1, "meters": 1,
                                       "km": 1000, "kilometre": 1000, "kilometres": 1000, "kilometer": 1000, "kilometers": 1000]
        for (i, word) in words.enumerated() {
            if let value = Double(word), i + 1 < words.count, let unit = units[words[i + 1]] { return (value * unit, [i, i + 1]) }
            for (name, unit) in units where word.hasSuffix(name) {
                if let value = Double(word.dropLast(name.count)), !word.dropLast(name.count).isEmpty { return (value * unit, [i]) }
            }
        }
        return (nil, [])
    }
}

// MARK: ⌘K composer

/// The ⌘K composer opens dataset searches directly. Keep explicit offline
/// place requests intact for the assistant’s local lookup. A pending
/// question takes priority over both routes.
enum CatalogComposerRoute {
    static func query(from draft: String) -> String? {
        var text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        for ellipsis in ["…", "..."] where text.hasSuffix(ellipsis) {
            text = String(text.dropLast(ellipsis.count)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let lower = text.lowercased()
        if lower == "find" || lower == "add data" || lower == "add data:" { return "" }
        for prefix in ["add data:", "add data ", "find "] where lower.hasPrefix(prefix) {
            // Both entry points respect explicit Assistant tasks such as
            // resuming a transfer or finding editable service features.
            if PhaseRouter.prefersCatalogAssistant(text) { return nil }
            return String(text.dropFirst(prefix.count)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return nil
    }
}

// MARK: Model seam

protocol CatalogQueryInterpreting: Sendable {
    /// Local inference only; nil or throw = fall back to keywords silently.
    func interpret(_ query: String, datasetTitles: [String]) async throws -> CatalogQueryModelReply?
}

struct CatalogInterpretationState: Equatable, Sendable {
    var current: CatalogQueryInterpretation?
    var isInterpreting = false
    var userEdited = false
}

/// The chips an interpretation applied, to tell a later user edit apart.
struct CatalogChipFingerprint: Equatable {
    var collection: CatalogCollection
    var categoryWords: String
    var areaKind: CatalogAreaKind
}

/// The first of the model's reply, the timeout and cancellation resumes the
/// waiting search model; the others' work is cancelled.
final class CatalogReplyGate: Sendable {
    private struct State {
        var continuation: CheckedContinuation<CatalogQueryModelReply?, Never>?
        var finished = false
        var tasks: [Task<Void, Never>] = []
    }
    private let state = Mutex(State())

    func start(_ continuation: CheckedContinuation<CatalogQueryModelReply?, Never>) {
        let finished = state.withLock { state in
            if !state.finished { state.continuation = continuation }
            return state.finished
        }
        if finished { continuation.resume(returning: nil) }
    }

    func add(_ task: Task<Void, Never>) {
        let finished = state.withLock { state in
            if !state.finished { state.tasks.append(task) }
            return state.finished
        }
        if finished { task.cancel() }
    }

    func finish(_ reply: CatalogQueryModelReply?) {
        let (continuation, tasks) = state.withLock { state -> (CheckedContinuation<CatalogQueryModelReply?, Never>?, [Task<Void, Never>]) in
            guard !state.finished else { return (nil, []) }
            state.finished = true
            defer { state.continuation = nil; state.tasks = [] }
            return (state.continuation, state.tasks)
        }
        continuation?.resume(returning: reply)
        for task in tasks { task.cancel() }
    }
}

/// The in-flight model reply and collection resolution (not observed).
struct CatalogInterpretationRun {
    var sequence: UInt64 = 0
    var task: Task<Void, Never>?
    var resolution: Task<Void, Never>?
    var applied: CatalogChipFingerprint?
    var timeout: Duration = .seconds(15)
}

// MARK: Query → chips

extension CatalogSearchModel {
    var interpretation: CatalogQueryInterpretation? { interpretationState.current }

    /// The words the search sends besides the category chip: the
    /// interpretation's data terms, or the raw query when there is none or
    /// the field was edited since (without Return). A chip or document
    /// change then searches what the field shows, never the previous
    /// sentence's terms.
    var searchText: String {
        guard let current = interpretationState.current, current.query == query else { return query }
        return current.dataTerms.joined(separator: " ")
    }

    /// Resolve the collection and rank its results with the same words.
    /// Once a chip is edited or removed, only the visible terms apply.
    var searchTerms: [String] {
        if let current = interpretationState.current, current.query == query, current.source == .keywords,
           !current.dataTerms.isEmpty, !current.categories.isEmpty, !current.keywordOrder.isEmpty,
           categoryWords == current.categories.joined(separator: " ") {
            return current.keywordOrder
        }
        return [searchText, categoryWords].filter { !$0.isEmpty }
    }

    var chipFingerprint: CatalogChipFingerprint {
        CatalogChipFingerprint(collection: collection, categoryWords: categoryWords, areaKind: areaKind)
    }

    /// The caption under the chips: how the sentence was understood, what
    /// could not be applied, and a requested release next to the pinned one.
    var interpretationSummary: String? {
        guard let i = interpretationState.current else { return nil }
        var parts = [collection.title]
        if !categoryWords.isEmpty { parts.append(categoryWords) }
        parts.append(areaKind.title)
        parts += i.unresolved
        if let hint = i.releaseHint {
            let pinned = descriptor.map { $0.release.pinned ? $0.release.id : "no fixed release" } ?? "each dataset's release"
            parts.append("asked for “\(hint)”; the catalog pins \(pinned)")
        }
        let prefix = i.source == .model ? "Understood on this Mac" : "Keywords"
        return "\(prefix): " + parts.joined(separator: " · ")
    }

    /// Return in the search field: keyword chips at once, then the local
    /// model's reply if it is still the current query and no chip was edited
    /// meanwhile. A missing or failing model leaves the keyword chips, with
    /// no alert and no search error.
    func submitQuery(_ input: String) {
        // Keep a pasted key out of both the local model prompt and search chips.
        let text = CatalogFirmsReport.containsKeyPath(input) ? "FIRMS" : input
        cancelInterpretation()
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        // Clearing the sentence clears the data and category chips it set,
        // unless the user edited them since; the area stays as chosen.
        if trimmed.isEmpty, interpretationState.current != nil, !interpretationState.userEdited,
           chipFingerprint == interpretationRun.applied {
            if !manualCollection { collection = .suggested }
            categoryWords = ""
        }
        query = text
        filters.datasetIds = []
        interpretationState = CatalogInterpretationState()
        interpretationRun.applied = nil
        guard !trimmed.isEmpty else { search(); return }
        let keywords = CatalogKeywordInterpreter.interpret(text)
        if keywords.isEmpty { search(); interpretationRun.applied = chipFingerprint } else { applyInterpretation(keywords) }
        // A literal title search already identifies cached datasets. An
        // inferred collection or area could hide those exact results.
        let titleWords = CatalogKeywordInterpreter.tokens(trimmed)
        func matchesTitle(in hits: [CatalogSearchHit]) -> Bool {
            titleWords.count >= 2 && hits.contains { CatalogKeywordInterpreter.tokens($0.title).starts(with: titleWords) }
        }
        let hasResolution = keywords.categories.contains {
            $0.hasSuffix("m") && $0.count > 1 && $0.dropLast().allSatisfy(\.isNumber)
        }
        guard let interpreter, !hasResolution, !matchesTitle(in: index) else { return }
        let sequence = interpretationRun.sequence
        let client = engineClient
        let timeout = interpretationRun.timeout
        interpretationState.isInterpreting = true
        interpretationRun.task = Task { @MainActor [weak self] in
            // Ask the full local index about literal titles. Only bundled
            // titles are ever included in the model's instruction context.
            let candidates = await Self.candidates(words: trimmed, client: client)
            guard self?.interpretationRun.sequence == sequence else { return }
            if titleWords.count >= 2, candidates?.titleMatch == true {
                self?.interpretationState.isInterpreting = false
                self?.interpretationRun.task = nil
                return
            }
            await self?.waitForIndex()
            let trusted = self?.index ?? []
            let ids = Set(candidates?.hits.map(\.datasetId) ?? [])
            // A large service can fill the first page. Retain the rest of
            // the trusted bundle even when that happens.
            let titles = (trusted.filter { ids.contains($0.datasetId) }
                          + trusted.filter { !ids.contains($0.datasetId) }).map(\.title)
            let reply = await Self.reply(from: interpreter, query: trimmed, titles: titles, timeout: timeout)
            guard let self, sequence == self.interpretationRun.sequence else { return }
            self.interpretationRun.task = nil
            self.interpretationState.isInterpreting = false
            // A chip the user changed meanwhile (through any control) wins,
            // and so does a field edited since, even without Return.
            guard !matchesTitle(in: self.index),
                  let reply, let interpretation = CatalogQueryInterpretation.validated(reply: reply, query: text),
                  !self.interpretationState.userEdited, self.query == text,
                  self.chipFingerprint == self.interpretationRun.applied else { return }
            self.applyInterpretation(interpretation)
        }
    }

    /// The one mapping from an interpretation to the chips (#362 calls it
    /// for "Open in Catalog"). Category words are set at once; the area only
    /// through the existing choosers, when it differs and can be built from
    /// local state; the data chip after an offline descriptor search of the
    /// interpreted words: the data terms and the categories, so a sentence
    /// a model files as categories only ("rivers and lakes") still names its
    /// collection (the user removes the data chip to widen it). The release
    /// chip stays the engine's pinned release.
    func applyInterpretation(_ interpretation: CatalogQueryInterpretation, resolve: Bool = true) {
        cancelInterpretation()
        var i = interpretation
        i.unresolved = []
        // The field shows the interpreted sentence, so `searchText` sends
        // its data terms (#362 applies a plan after `showCatalog(query:)`).
        if query != i.query { query = i.query }
        // Set first: the searches the choosers start read `searchText`.
        interpretationState.current = i
        interpretationState.userEdited = false
        categoryWords = i.categories.joined(separator: " ")
        let before = areaKind
        switch i.area {
        case .none: break
        case .mapExtent: if areaKind != .mapExtent { chooseArea(.mapExtent) }
        case .currentView:
            // Choosing it again would replace the frozen snapshot.
            if areaKind.name != "current_view" { chooseCurrentView() }
        case .routeCorridor(let distanceM):
            if let feature = singleSelectedFeature {
                // Exactly the kind `chooseRouteCorridor` builds: equal means unchanged.
                if areaKind != .routeCorridor(line: [], distanceM: distanceM, feature: feature) {
                    chooseRouteCorridor(distanceM: distanceM)
                }
            } else {
                i.unresolved.append("Route corridor needs one selected line")
            }
        case .selectedPolygon:
            if let feature = singleSelectedFeature {
                if areaKind != .selectedPolygon(feature: feature) { chooseSelectedPolygon() }
            } else {
                i.unresolved.append("Selected polygon needs one selected polygon feature")
            }
        case .place(let name):
            i.unresolved.append("Find “\(name)” with Area › Place…")
        }
        interpretationState.current = i
        interpretationRun.applied = chipFingerprint
        // A chooser already searched with these words.
        if areaKind == before { search() }

        guard resolve, !manualCollection else { return }
        let words = searchTerms.joined(separator: " ")
        guard !words.isEmpty else { setInterpretedCollection(.suggested, for: i); return }
        let client = engineClient
        let named = Set(i.dataTerms)
        let sequence = interpretationRun.sequence
        let filters = filters
        let area = areaKind
        interpretationRun.resolution = Task { @MainActor [weak self] in
            let page = await Self.candidates(words: words, client: client, filters: filters, area: area)
            guard let self, sequence == self.interpretationRun.sequence, self.query == i.query else { return }
            self.setInterpretedCollection(Self.resolveCollection(page?.collectionTerms ?? [:], named: named), for: i)
        }
    }

    /// The ✕ of a chip: data goes back to Suggested, the category words are
    /// cleared, the area goes back to the map extent. The release is the
    /// engine's pinned release and cannot be removed. Each removal searches
    /// again, so the results follow.
    func removeChip(_ kind: CatalogFilterChip.Kind) {
        switch kind {
        case .data:
            manualCollection = false
            collection = .suggested
            interpretationState.current?.dataTerms = []
        case .category:
            categoryWords = ""
            interpretationState.current?.categories = []
        case .area:
            interpretationState.current?.area = .none
            interpretationState.current?.unresolved = []
            interpretationState.userEdited = true
            // Choosing another area searches; the map extent again does not.
            if areaKind != .mapExtent { chooseArea(.mapExtent); return }
        case .release: return
        }
        interpretationState.userEdited = true
        search()
    }

    /// Whether the chip shows a ✕.
    func canRemoveChip(_ kind: CatalogFilterChip.Kind) -> Bool {
        switch kind {
        case .data: collection != .suggested
        case .category: !categoryWords.isEmpty
        case .area: areaKind != .mapExtent || (interpretationState.current.map { $0.area != .none } ?? false)
        case .release: false
        }
    }

    /// A sidebar browse or a new query: no reply in flight applies anymore.
    func resetInterpretation() {
        cancelInterpretation()
        interpretationState = CatalogInterpretationState()
        interpretationRun.applied = nil
    }

    /// Wait for the model reply and the collection resolution in flight,
    /// then for the searches they started (tests).
    func settleInterpretation() async {
        await interpretationRun.task?.value
        await interpretationRun.resolution?.value
        await settle()
    }

    private func cancelInterpretation() {
        interpretationRun.sequence &+= 1
        interpretationRun.resolution?.cancel()
        interpretationRun.resolution = nil
        interpretationRun.task?.cancel()
        interpretationRun.task = nil
        interpretationState.isInterpreting = false
    }

    /// The resolved data chip, unless a newer interpretation or a user edit
    /// came first. A changed collection starts a new filtered search.
    private func setInterpretedCollection(_ collection: CatalogCollection, for interpretation: CatalogQueryInterpretation) {
        guard query == interpretation.query, interpretationState.current?.query == interpretation.query,
              interpretationState.current?.source == interpretation.source,
              interpretationState.current?.dataTerms == interpretation.dataTerms,
              !interpretationState.userEdited, chipFingerprint == interpretationRun.applied else { return }
        guard self.collection != collection else { return }
        self.collection = collection
        interpretationRun.applied = chipFingerprint
        search()
    }

    /// The model's reply within `timeout`; `nil` on a throw, a timeout or
    /// cancellation by the next query.
    /// It returns at the timeout even when the model is still loading: the
    /// work is cancelled, not waited for.
    nonisolated static func reply(from interpreter: any CatalogQueryInterpreting, query: String, titles: [String],
                                  timeout: Duration) async -> CatalogQueryModelReply? {
        let gate = CatalogReplyGate()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                gate.start(continuation)
                gate.add(Task.detached {
                    let reply = (try? await interpreter.interpret(query, datasetTitles: titles)) ?? nil
                    gate.finish(reply)
                })
                gate.add(Task.detached {
                    try? await Task.sleep(for: timeout)
                    gate.finish(nil)
                })
            }
        } onCancel: {
            gate.finish(nil)
        }
    }

    /// The one collection the interpreted words point to, from the engine's
    /// offline descriptor search: the collection whose datasets match the
    /// most of the words; on a tie, the one a data term names (`places` is
    /// Overture · Places, not Natural Earth's Populated Places). Otherwise
    /// Suggested.
    nonisolated static func candidates(words: String, client: any CatalogEngineClient,
                                       filters: CatalogSearchFilters? = nil,
                                       area: CatalogAreaKind? = nil) async -> CatalogSearchPage? {
        let request = CatalogSearchRequest(text: words, area: area, limit: 40, filters: filters)
        return try? await Task.detached {
            let text = try client.catalogSearch(requestJson: CatalogJSON.encodeText(request))
            return try CatalogJSON.decode(CatalogSearchPage.self, from: text)
        }.value
    }

    nonisolated static func resolveCollection(_ groups: [String: [String]], named: Set<String>) -> CatalogCollection {
        guard let best = groups.values.map(\.count).max(), best > 0 else { return .suggested }
        let leaders = groups.filter { $0.value.count == best }.map { key, _ -> CatalogCollection in
            if key.hasPrefix("overture.") { return .overture(product: String(key.dropFirst("overture.".count))) }
            if key == "administrative-boundaries" { return .administrativeBoundaries }
            if key == "natural-earth" { return .naturalEarth }
            if key == "elevation" { return .elevation }
            return .suggested
        }
        if leaders.count == 1, let only = leaders.first { return only }
        let namedLeaders = leaders.filter { names($0, named) }
        return namedLeaders.count == 1 ? namedLeaders[0] : .suggested
    }

    private nonisolated static func names(_ collection: CatalogCollection, _ terms: Set<String>) -> Bool {
        let words: [String] = switch collection {
        case .overture(let product): [product.replacingOccurrences(of: "_", with: " ")]
        case .naturalEarth: ["natural earth"]
        case .administrativeBoundaries: ["administrative boundaries", "gbopen", "gadm"]
        case .elevation: ["elevation"]
        default: []
        }
        return terms.contains { term in words.contains { $0 == term || $0 == term + "s" || $0 + "s" == term } }
    }
}

// MARK: Presentation

/// Board 04 callout 3: "Understood as" with the source of the
/// interpretation, the chips (each removable but the release) and the
/// one-line summary. "Filters" when nothing was interpreted. Ported from the
/// concept's CatalogView header (design/native-v0.2/Sources/CartographyConcept/Catalog.swift).
@MainActor
struct CatalogInterpretationRow<Chip: View>: View {
    @Bindable var model: CatalogSearchModel
    let chip: (CatalogFilterChip) -> Chip

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    lead
                    ForEach(model.chips) { item in
                        HStack(spacing: 2) {
                            chip(item)
                            if model.canRemoveChip(item.kind) {
                                Button { model.removeChip(item.kind) } label: {
                                    Image(systemName: "xmark.circle.fill")
                                }
                                .buttonStyle(.plain).foregroundStyle(.tertiary).font(.caption)
                                .help("Remove the \(item.label.lowercased()) filter")
                                .accessibilityLabel("Remove \(item.label) filter")
                            }
                            if item.kind == .release, let hint = model.interpretation?.releaseHint {
                                Text("asked for “\(hint)”").font(.caption2).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            }
            if model.interpretationState.isInterpreting {
                HStack(spacing: 4) {
                    ProgressView().controlSize(.mini)
                    Text("Interpreting on this Mac…")
                }
                .font(.caption).foregroundStyle(.secondary)
            } else if let summary = model.interpretationSummary {
                Text(summary).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                    .help(summary)
            }
        }
    }

    @ViewBuilder private var lead: some View {
        if let interpretation = model.interpretation {
            Text("Understood as").font(.caption).foregroundStyle(.secondary)
            Group {
                if interpretation.source == .model {
                    Label("On this Mac", systemImage: "sparkles")
                } else {
                    Label("Keywords", systemImage: "textformat")
                }
            }
            .font(.caption2.weight(.medium)).foregroundStyle(.secondary)
            .help(interpretation.source == .model ? "Interpreted by the local model on this Mac"
                  : "Interpreted from keywords; no model was used")
        } else {
            Text("Filters").font(.caption).foregroundStyle(.secondary)
        }
    }
}
