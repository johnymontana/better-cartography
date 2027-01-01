// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// A canned local-model reply: never a real model (#777).
struct StubCatalogInterpreter: CatalogQueryInterpreting {
    enum Behaviour: Sendable { case json(String), reply(CatalogQueryModelReply?), fail, hang }
    let behaviour: Behaviour
    var delay: Duration = .zero

    init(_ behaviour: Behaviour, delay: Duration = .zero) { self.behaviour = behaviour; self.delay = delay }

    func interpret(_ query: String, datasetTitles: [String]) async throws -> CatalogQueryModelReply? {
        if delay > .zero { try await Task.sleep(for: delay) }
        switch behaviour {
        case .json(let text): return try JSONDecoder().decode(CatalogQueryModelReply.self, from: Data(text.utf8))
        case .reply(let reply): return reply
        case .fail: throw CancellationError()
        case .hang: try await Task.sleep(for: .seconds(60)); return nil
        }
    }
}

@MainActor
struct CatalogQueryInterpretationTests {
    /// Keywords can tie across collections when the model supplies a more specific data term.
    struct Phrase: Sendable {
        let text: String
        let modelJSON: String
        let collection: CatalogCollection
        var keywordCollection: CatalogCollection? = nil
        let categoryWords: String
        let areaTitle: String
        let release: String?
        let unresolved: Bool
    }

    nonisolated static let phrases: [Phrase] = [
        Phrase(text: "huts, viewpoints and water sources along the route",
               modelJSON: #"{"dataTerms":["places"],"categories":["huts","viewpoints","water"],"area":"route_corridor","placeName":null,"corridorM":500,"release":null}"#,
               collection: .overture(product: "places"), categoryWords: "huts viewpoints water",
               areaTitle: "Map extent", release: nil, unresolved: true),
        Phrase(text: "rivers and lakes in the current view",
               modelJSON: #"{"dataTerms":["hydrography"],"categories":["rivers","lakes"],"area":"current_view","placeName":null,"corridorM":null,"release":null}"#,
               collection: .naturalEarth, keywordCollection: .suggested, categoryWords: "rivers lakes",
               areaTitle: "Current view", release: nil, unresolved: false),
        Phrase(text: "elevation for this map",
               modelJSON: #"{"dataTerms":["elevation"],"categories":[],"area":"map_extent","placeName":null,"corridorM":null,"release":null}"#,
               collection: .elevation, categoryWords: "", areaTitle: "Map extent", release: nil, unresolved: false),
        Phrase(text: "building footprints",
               modelJSON: #"{"dataTerms":["buildings"],"categories":["footprints"],"area":"none","placeName":null,"corridorM":null,"release":null}"#,
               collection: .overture(product: "buildings"), categoryWords: "footprints", areaTitle: "Map extent", release: nil, unresolved: false),
        Phrase(text: "roads and trails, latest release",
               modelJSON: #"{"dataTerms":["transportation"],"categories":["roads","trails"],"area":"none","placeName":null,"corridorM":null,"release":"latest"}"#,
               collection: .overture(product: "transportation"), keywordCollection: .suggested,
               categoryWords: "roads trails", areaTitle: "Map extent",
               release: "latest", unresolved: false),
    ]

    private func model(_ client: RecordingCatalogClient, interpreter: (any CatalogQueryInterpreting)? = nil)
        -> (CatalogSearchModel, MapDocument) {
        let document = MapDocument()
        let model = CatalogSearchModel(document: document, client: client, launcher: NotInThisBuildLauncher())
        model.interpreter = interpreter
        return (model, document)
    }

    private func expectChips(_ model: CatalogSearchModel, _ phrase: Phrase, source: CatalogInterpretationSource,
                             sourceLocation: SourceLocation = #_sourceLocation) {
        #expect(model.interpretation?.source == source, "\(phrase.text)", sourceLocation: sourceLocation)
        let expected = source == .keywords ? (phrase.keywordCollection ?? phrase.collection) : phrase.collection
        #expect(model.collection == expected, "\(phrase.text): \(model.collection)", sourceLocation: sourceLocation)
        #expect(model.categoryWords == phrase.categoryWords, "\(phrase.text)", sourceLocation: sourceLocation)
        #expect(model.areaKind.title == phrase.areaTitle, "\(phrase.text)", sourceLocation: sourceLocation)
        #expect(model.interpretation?.releaseHint == phrase.release, "\(phrase.text)", sourceLocation: sourceLocation)
        #expect((model.interpretation?.unresolved.isEmpty == false) == phrase.unresolved, "\(phrase.text)", sourceLocation: sourceLocation)
        #expect(model.searchError == nil, sourceLocation: sourceLocation)
        // The release chip is still the engine's pinned release, not the hint.
        #expect(model.chips.first { $0.kind == .release }?.editable == false, sourceLocation: sourceLocation)
        #expect(model.chips.first { $0.kind == .release }?.value == "Choose a dataset", sourceLocation: sourceLocation)
    }

    // MARK: Five phrases

    @Test(arguments: phrases.indices)
    func modelReplyProducesTheExpectedChips(_ index: Int) async throws {
        let phrase = Self.phrases[index]
        let client = RecordingCatalogClient()
        let (model, document) = model(client, interpreter: StubCatalogInterpreter(.json(phrase.modelJSON)))
        defer { document.close() }
        model.query = phrase.text
        model.submitQuery(model.query)
        await model.settleInterpretation()
        expectChips(model, phrase, source: .model)
        #expect(model.interpretationSummary?.hasPrefix("Understood on this Mac: ") == true)
        // Interpretation sends nothing: only offline descriptor searches.
        #expect(client.calls.allSatisfy { if case .search = $0 { true } else { false } }, "\(client.calls)")
        #expect(!model.visibleHits.isEmpty, "\(phrase.text)")
    }

    @Test(arguments: phrases.indices)
    func keywordsProduceTheExpectedChipsWithoutAModel(_ index: Int) async throws {
        let phrase = Self.phrases[index]
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        model.submitQuery(phrase.text)
        await model.settleInterpretation()
        expectChips(model, phrase, source: .keywords)
        #expect(model.interpretationSummary?.hasPrefix("Keywords: ") == true)
        #expect(client.calls.allSatisfy { if case .search = $0 { true } else { false } }, "\(client.calls)")
        #expect(!model.visibleHits.isEmpty, "\(phrase.text)")
    }

    @Test func hydrographyPublisherAloneDoesNotSupplyARiverOrLakeMatch() async throws {
        let client = RecordingCatalogClient()
        // A publisher-only match from USGS National Hydrography cannot
        // supply an extra term to the global river and lake archives.
        let words = ["hydrography", "rivers", "lakes"]
        let page = await CatalogSearchModel.candidates(words: words.joined(separator: " "), client: client)
        let groups = try #require(page?.collectionTerms)
        #expect(groups["natural-earth"] == words)
        #expect(groups["other"] == ["rivers", "lakes"])
        #expect(CatalogSearchModel.resolveCollection(groups, named: ["hydrography"]) == .naturalEarth)

        let broad = await CatalogSearchModel.candidates(words: "rivers lakes", client: client)
        let tied = try #require(broad?.collectionTerms)
        #expect(tied["natural-earth"] == ["rivers", "lakes"])
        #expect(tied["other"] == ["rivers", "lakes"])
        #expect(CatalogSearchModel.resolveCollection(tied, named: []) == .suggested)
        #expect(CatalogSearchModel.resolveCollection(tied, named: ["natural earth"]) == .naturalEarth)
    }

    @Test func keywordInterpreterIsDeterministic() {
        let route = CatalogKeywordInterpreter.interpret("huts, viewpoints and water sources along the route")
        #expect(route.dataTerms.isEmpty && route.categories == ["huts", "viewpoints", "water"])
        #expect(route.area == .routeCorridor(distanceM: 500) && route.source == .keywords)
        #expect(CatalogKeywordInterpreter.interpret("rivers and lakes in the current view").area == .currentView)
        let elevation = CatalogKeywordInterpreter.interpret("elevation for this map")
        #expect(elevation.dataTerms == ["elevation"] && elevation.categories.isEmpty && elevation.area == .mapExtent)
        let buildings = CatalogKeywordInterpreter.interpret("building footprints")
        #expect(buildings.dataTerms == ["building"] && buildings.categories == ["footprints"] && buildings.area == .none)
        let roads = CatalogKeywordInterpreter.interpret("roads and trails, latest release")
        #expect(roads.categories == ["roads", "trails"] && roads.releaseHint == "latest")
        #expect(CatalogKeywordInterpreter.interpret("places release 2026-09-17.0").releaseHint == "2026-09-17.0")
        #expect(CatalogKeywordInterpreter.interpret("huts within 1.5 km of the route").area == .routeCorridor(distanceM: 1500))
        #expect(CatalogKeywordInterpreter.interpret("huts along the route 200m").area == .routeCorridor(distanceM: 200))
        #expect(CatalogKeywordInterpreter.interpret("Natural Earth rivers").dataTerms == ["natural earth"])
    }

    @Test func mixedKeywordsKeepTheFirstSubjectAcrossCollectionAndResultSearches() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        model.submitQuery("Get trails and elevation here")
        await model.settleInterpretation()
        #expect(model.interpretation?.dataTerms == ["elevation"])
        #expect(model.categoryWords == "trails here")
        #expect(model.visibleHits.prefix(3).contains { $0.datasetId == "overture.transportation" })
        let requests = try client.calls.compactMap { call -> String? in
            guard case .search(let json) = call else {
                Issue.record("Submission should only search offline")
                return nil
            }
            return try CatalogJSON.decode(CatalogSearchRequest.self, from: json).text
        }
        #expect(requests.count >= 2)
        #expect(requests.allSatisfy { $0 == "trails and elevation here" })

        var chips = model.chips
        chips[1].value = "rivers"
        model.chips = chips
        await model.settle()
        #expect(model.searchTerms == ["elevation", "rivers"])
        model.removeChip(.category)
        await model.settle()
        #expect(model.searchTerms == ["elevation"])

        model.submitQuery("Get elevation and trails here")
        await model.settleInterpretation()
        #expect(model.searchTerms == ["elevation", "and", "trails", "here"])
        model.removeChip(.data)
        await model.settle()
        #expect(model.searchTerms == ["trails here"])
    }

    @Test func orderedKeywordsKeepOnlyValidatedTermsAndNormalizedPhrases() {
        let text = "rivers rivers and Natural Earth 1 metre DEM " + String(repeating: "x", count: 41)
        let parsed = CatalogKeywordInterpreter.interpret(text)
        #expect(parsed.dataTerms == ["natural earth", "dem"])
        #expect(parsed.categories == ["rivers", "1m"])
        #expect(parsed.keywordOrder == ["rivers", "and", "natural earth", "1m", "dem"])
        let many = CatalogKeywordInterpreter.interpret(
            "one two three four five six seven eight nine places buildings elevation divisions addresses poi dem")
        #expect(many.keywordOrder.count == 14)
        #expect(!many.keywordOrder.contains("nine") && !many.keywordOrder.contains("dem"))
    }

    // MARK: Validation

    @Test func malformedHallucinatedOrOverlongRepliesFallBack() {
        let q = "rivers"
        #expect(CatalogQueryInterpretation.fromModelJSON("not json", query: q) == nil)
        #expect(CatalogQueryInterpretation.fromModelJSON(#"{"dataTerms":["rivers"]}"#, query: q) == nil)
        // An area kind the app does not have.
        #expect(CatalogQueryInterpretation.fromModelJSON(#"{"dataTerms":["rivers"],"categories":[],"area":"bbox"}"#, query: q) == nil)
        // A place with no name is not a place.
        #expect(CatalogQueryInterpretation.fromModelJSON(#"{"dataTerms":[],"categories":[],"area":"place"}"#, query: q) == nil)
        // Nothing usable at all.
        #expect(CatalogQueryInterpretation.fromModelJSON(#"{"dataTerms":["<script>"],"categories":["a;b"],"area":"none"}"#, query: q) == nil)
        // Overlong JSON.
        let long = #"{"dataTerms":["\#(String(repeating: "x", count: 5000))"],"categories":[],"area":"none"}"#
        #expect(CatalogQueryInterpretation.fromModelJSON(long, query: q) == nil)

        // Terms are lowercased, trimmed, deduped and capped; bad ones dropped.
        let reply = CatalogQueryModelReply(
            dataTerms: [" Rivers ", "rivers", "a", "b", "c", "d", "e", "f", String(repeating: "y", count: 41)],
            categories: ["Huts", "huts", "drinking_water", "view-point", "bad/term", "1", "2", "3", "4", "5", "6", "7"],
            area: "route_corridor", placeName: nil, corridorM: 1e9, release: "2026-09-17.0; drop table")
        let i = try? #require(CatalogQueryInterpretation.validated(reply: reply, query: q))
        #expect(i?.dataTerms == ["rivers", "a", "b", "c", "d", "e"])
        #expect(i?.categories == ["huts", "drinking_water", "view-point", "1", "2", "3", "4", "5"])
        #expect(i?.area == .routeCorridor(distanceM: 50_000))
        #expect(i?.releaseHint == nil)
        let low = CatalogQueryModelReply(dataTerms: ["roads"], categories: [], area: "route_corridor",
                                         placeName: nil, corridorM: 1, release: "Latest")
        #expect(CatalogQueryInterpretation.validated(reply: low, query: q)?.area == .routeCorridor(distanceM: 10))
        #expect(CatalogQueryInterpretation.validated(reply: low, query: q)?.releaseHint == "latest")
        let place = CatalogQueryModelReply(dataTerms: ["places"], categories: [], area: "place",
                                           placeName: "  Grand   Teton ", corridorM: nil, release: "v2026.09")
        #expect(CatalogQueryInterpretation.validated(reply: place, query: q)?.area == .place(name: "Grand Teton"))
        #expect(CatalogQueryInterpretation.validated(reply: place, query: q)?.releaseHint == "v2026.09")
        // The wire format is camelCase, as FoundationModels emits it.
        #expect(CatalogQueryInterpretation.fromModelJSON(
            #"{"dataTerms":["places"],"categories":["huts","viewpoints","water"],"area":"route_corridor","placeName":null,"corridorM":500,"release":null}"#,
            query: q)?.area == .routeCorridor(distanceM: 500))
    }

    @Test func malformedModelReplyKeepsKeywordChipsWithoutAnError() async throws {
        for behaviour: StubCatalogInterpreter.Behaviour in [
            .json(#"{"dataTerms":["<x>"],"categories":[],"area":"somewhere"}"#),
            .reply(CatalogQueryModelReply(dataTerms: [], categories: [], area: "outer_space", placeName: nil, corridorM: nil, release: nil)),
            .reply(nil), .fail,
        ] {
            let client = RecordingCatalogClient()
            let (model, document) = model(client, interpreter: StubCatalogInterpreter(behaviour))
            model.submitQuery("building footprints")
            await model.settleInterpretation()
            #expect(model.interpretation?.source == .keywords, "\(behaviour)")
            #expect(model.collection == .overture(product: "buildings"))
            #expect(model.categoryWords == "footprints")
            #expect(model.searchError == nil && !model.interpretationState.isInterpreting)
            document.close()
        }
    }

    @Test func hangingModelTimesOutToKeywords() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client, interpreter: StubCatalogInterpreter(.hang))
        defer { document.close() }
        model.interpretationRun.timeout = .milliseconds(50)
        model.submitQuery("roads and trails")
        #expect(model.interpretationState.isInterpreting)
        await model.settleInterpretation()
        #expect(!model.interpretationState.isInterpreting)
        // The regional OSM presets and Overture Transportation both match
        // these words. A timeout supplies no explicit collection name.
        #expect(model.interpretation?.source == .keywords && model.collection == .suggested)
        #expect(model.visibleHits.contains { $0.datasetId == "overture.transportation" })
        #expect(model.visibleHits.contains { $0.datasetId == "osm.liechtenstein-trails" })
        #expect(model.searchError == nil)
    }

    // MARK: Late replies

    @Test func lateReplyAfterAChipEditIsIgnored() async throws {
        let client = RecordingCatalogClient()
        let json = #"{"dataTerms":["places"],"categories":["huts"],"area":"current_view"}"#
        let (model, document) = model(client, interpreter: StubCatalogInterpreter(.json(json), delay: .milliseconds(100)))
        defer { document.close() }
        model.submitQuery("building footprints")
        var chips = model.chips
        chips[1].value = "roofs"
        model.chips = chips
        await model.settleInterpretation()
        #expect(model.interpretation?.source == .keywords)
        #expect(model.categoryWords == "roofs" && model.areaKind == .mapExtent)

        // Any other control (the Data picker sets the collection directly).
        model.submitQuery("building footprints")
        model.collection = .naturalEarth
        await model.settleInterpretation()
        #expect(model.interpretation?.source == .keywords && model.collection == .naturalEarth)
        #expect(model.areaKind == .mapExtent)
    }

    @Test func lateReplyForAnOlderQueryIsIgnored() async throws {
        let client = RecordingCatalogClient()
        let json = #"{"dataTerms":["places"],"categories":["huts"],"area":"current_view"}"#
        let stub = StubCatalogInterpreter(.json(json), delay: .milliseconds(100))
        let (model, document) = model(client, interpreter: stub)
        defer { document.close() }
        model.submitQuery("huts")
        model.interpreter = nil
        model.submitQuery("building footprints")
        await model.settleInterpretation()
        try await Task.sleep(for: .milliseconds(200))
        await model.settleInterpretation()
        #expect(model.interpretation?.query == "building footprints" && model.interpretation?.source == .keywords)
        #expect(model.collection == .overture(product: "buildings") && model.areaKind == .mapExtent)
        // Clear drops the interpretation and the chips it set.
        model.submitQuery("")
        await model.settleInterpretation()
        #expect(model.interpretation == nil && model.collection == .suggested && model.categoryWords.isEmpty)
        #expect(model.query.isEmpty && model.searchError == nil)
        // A sidebar browse drops the interpretation.
        model.browse(.naturalEarth)
        await model.settleInterpretation()
        #expect(model.interpretation == nil && model.categoryWords.isEmpty)
    }

    // MARK: Removing chips

    @Test func removingTheCategoryChipSearchesAgainAndChangesTheResults() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        // Other providers also match both words. Keep the collection fixed to test category removal.
        model.chooseCollection(.naturalEarth)
        await model.settle()
        model.submitQuery("rivers and lakes in the current view")
        await model.settleInterpretation()
        #expect(model.collection == .naturalEarth && model.categoryWords == "rivers lakes")
        let before = model.visibleHits.map(\.datasetId), calls = client.calls.count
        #expect(model.canRemoveChip(.category) && !model.canRemoveChip(.release))
        model.removeChip(.category)
        await model.settleInterpretation()
        #expect(model.categoryWords.isEmpty && model.collection == .naturalEarth)
        let searches = client.calls.dropFirst(calls)
        #expect(searches.count == 1)
        if case .search(let json) = searches.first { #expect(!json.contains("rivers") && !json.contains("lakes"), "\(json)") }
        else { Issue.record("expected a search") }
        #expect(model.visibleHits.map(\.datasetId) != before)
        #expect(model.visibleHits.count > before.count)

        // The area chip goes back to the map extent; the release cannot go.
        model.removeChip(.area)
        await model.settleInterpretation()
        #expect(model.areaKind == .mapExtent)
        let count = client.calls.count
        model.removeChip(.release)
        await model.settleInterpretation()
        #expect(client.calls.count == count)
        #expect(client.calls.allSatisfy { if case .search = $0 { true } else { false } })
    }

    @Test func removingTheDataChipShowsEveryCollection() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        // Natural Earth still matches "viewpoint" after clearing the data chip.
        model.chooseCollection(.overture(product: "places"))
        await model.settle()
        model.submitQuery("huts, viewpoints and water sources along the route")
        await model.settleInterpretation()
        let before = model.visibleHits.map(\.datasetId)
        #expect(before == ["overture.places"])
        #expect(model.interpretationSummary?.contains("Route corridor needs one selected line") == true)
        model.removeChip(.data)
        await model.settleInterpretation()
        #expect(model.collection == .suggested && model.interpretation?.dataTerms.isEmpty == true)
        #expect(model.visibleHits.map(\.datasetId) != before)
        #expect(model.visibleHits.contains { $0.datasetId.hasPrefix("natural-earth.") })
        #expect(client.calls.allSatisfy { if case .search = $0 { true } else { false } })
    }

    @Test func releaseHintIsShownBesideThePinnedRelease() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        model.submitQuery("roads and trails, latest release")
        await model.settleInterpretation()
        model.select("overture.transportation")
        await model.settle()
        let pinned = try #require(model.descriptor?.release.id)
        #expect(model.chips.first { $0.kind == .release }?.value.hasPrefix(pinned) == true)
        #expect(model.interpretationSummary?.contains("asked for “latest”; the catalog pins \(pinned)") == true)
    }

    @Test func applyInterpretationLeavesAnEqualAreaAlone() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        model.chooseCurrentView()
        await model.settle()
        let snapshot = model.areaKind
        let interpretation = CatalogQueryInterpretation(query: "rivers in the current view", source: .model, dataTerms: ["rivers"],
                                                        categories: [], area: .currentView, releaseHint: nil, unresolved: [])
        model.applyInterpretation(interpretation)
        await model.settleInterpretation()
        #expect(model.areaKind == snapshot)
        // A place is never looked up: the area stays and the summary says how.
        model.applyInterpretation(CatalogQueryInterpretation(query: "huts near Jackson", source: .model, dataTerms: ["places"],
                                                             categories: ["huts"], area: .place(name: "Jackson"),
                                                             releaseHint: nil, unresolved: []))
        await model.settleInterpretation()
        #expect(model.areaKind == snapshot)
        #expect(model.interpretationSummary?.contains("Find “Jackson” with Area › Place…") == true)
    }

    // MARK: Stale field, index

    /// A field edited without Return: a chip or document change searches
    /// the words the field shows, not the previous sentence's data terms,
    /// and a late model reply for the old sentence does not apply.
    @Test func editedFieldSearchesWhatItShows() async throws {
        let client = RecordingCatalogClient()
        let json = #"{"dataTerms":["elevation"],"categories":[],"area":"map_extent"}"#
        let (model, document) = model(client, interpreter: StubCatalogInterpreter(.json(json), delay: .milliseconds(100)))
        defer { document.close() }
        model.submitQuery("elevation for this map")
        #expect(model.searchText == "elevation")
        model.query = "roads"
        #expect(model.searchText == "roads")
        await model.settleInterpretation()
        #expect(model.interpretation?.source == .keywords, "the reply for the old sentence is ignored")
        let calls = client.calls.count
        var chips = model.chips
        chips[1].value = "trails"
        model.chips = chips
        await model.settle()
        let searches = client.calls.dropFirst(calls)
        #expect(searches.count == 1)
        if case .search(let json) = searches.first {
            #expect(json.contains("roads trails") && !json.contains("elevation"), "\(json)")
        } else { Issue.record("expected a search") }
        // Back to the interpreted sentence: its data terms again.
        model.query = "elevation for this map"
        #expect(model.searchText == "elevation")
    }

    /// `applyInterpretation` from outside the field (#362) shows the sentence.
    @Test func applyInterpretationShowsItsSentence() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        model.applyInterpretation(CatalogQueryInterpretation(query: "building footprints", source: .model, dataTerms: ["buildings"],
                                                             categories: ["footprints"], area: .none, releaseHint: nil, unresolved: []))
        #expect(model.query == "building footprints" && model.searchText == "buildings")
        await model.settleInterpretation()
        #expect(model.collection == .overture(product: "buildings"))
    }

    @Test func aLiteralLookoutTitleKeepsItsSourcesVisible() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client, interpreter: StubCatalogInterpreter(.json(Self.phrases[0].modelJSON)))
        defer { document.close() }
        model.loadIndex()
        await model.settle()
        model.submitQuery("Montana fire lookouts")
        await model.settleInterpretation()
        #expect(model.interpretation?.source == .keywords)
        #expect(model.collection == .suggested)
        #expect(Set(model.visibleHits.map(\.datasetId)).isSuperset(of: ["gnis.montana-lookout-sites", "ffla.montana-lookouts"]))
    }

    /// The first search superseded by a submitted query in the same turn
    /// (⌘K "Find …" on a catalog never opened) still leaves the index filled.
    @Test func supersededFirstSearchStillFillsTheIndex() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        model.loadIndex()
        model.search()
        model.submitQuery("rivers")
        await model.settleInterpretation()
        #expect(model.page?.text.isEmpty == false)
        #expect(!model.overtureProducts.isEmpty)
        #expect(model.index.contains { $0.datasetId.hasPrefix("natural-earth.") })
        // Loaded once.
        let calls = client.calls.count
        model.loadIndex()
        await model.settle()
        #expect(client.calls.count == calls)
    }

    // MARK: ⌘K composer

    @Test func composerRouteMatchesFindAndAddData() {
        let table: [(String, String?)] = [
            ("Find rivers", "rivers"),
            ("Find editable trails here", nil),
            ("Add data: editable trails", nil),
            ("Find an OSM PBF within my budget", nil),
            ("Find OpenStreetMap trails", "OpenStreetMap trails"),
            ("Find “editable trails”", "“editable trails”"),
            ("Find OpenTopography quota", nil),
            ("Find 1 m DEM via OpenTopography", nil),
            ("Add data: USGS 1m via Open Topography", nil),
            ("Find OpenTopography", "OpenTopography"),
            ("Find “OpenTopography quota”", "“OpenTopography quota”"),
            ("Find Overture Buildings", "Overture Buildings"),
            ("Find my saved Overture Buildings dataset", nil),
            ("Get building outlines for this district", nil),
            ("Find my saved station collection", nil),
            ("Find my saved 1m DEM", nil),
            ("Find my paused 1 m survey", nil),
            ("Find 1m DEM", "1m DEM"),
            ("Find my saved S1M", nil),
            ("Find my paused S1M", nil),
            ("Find S1M", "S1M"),
            ("Find “my paused S1M”", "“my paused S1M”"),
            ("Find GEBCO source types", "GEBCO source types"),
            ("Find which depths here are measured", nil),
            ("Find “which depths here are measured”", "“which depths here are measured”"),
            ("Find “my saved 1m DEM”", "“my saved 1m DEM”"),
            ("Find My Sources…", nil),
            ("FIND my paused download", nil),
            ("Find “My Sources”", "“My Sources”"),
            ("Find `paused download`", "`paused download`"),
            ("Find stations near Brussels", "stations near Brussels"),
            ("find huts along the route…", "huts along the route"),
            ("FIND  roads...", "roads"),
            ("Add data roads", "roads"),
            ("add data: huts", "huts"),
            ("Add data:huts", "huts"),
            ("Find", ""),
            ("find…", ""),
            ("Add data", ""),
            ("Findings from the last run", nil),
            ("Finder", nil),
            ("Add database", nil),
            ("Make this river's stroke thinner", nil),
            ("Inspect the selected layer", nil),
            ("", nil),
        ]
        for (draft, expected) in table {
            #expect(CatalogComposerRoute.query(from: draft) == expected, "\(draft)")
        }
    }
}
