// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation
import FoundationModels
import Testing

@MainActor
struct CatalogPlaceNamesTests {
    @Test func composerLeavesOfflinePlaceDraftsIntactForLocalLookup() throws {
        let document = MapDocument()
        defer { document.close() }
        let chat = document.chatModel
        let composer = AgentComposerPresentation()
        composer.onOpenCatalog = { _ in Issue.record("Unexpected dataset search"); return false }
        composer.onGoToPlace = { Issue.record("Unexpected geocoder") }

        for draft in ["Find a place offline", "FIND  places offline…", "Search offline places for München",
                      "Locate Springfield offline", "Find a place offline called “Overture Places”",
                      "Find a place offline called “Natural Earth”"] {
            chat.composer = draft
            #expect(composer.catalogQuery(chat) == nil)
            #expect(!composer.submitCatalogRoute(chat))
            #expect(chat.composer == draft)
            let bridge = try ToolBridge(invoker: document.engine, runID: UUID())
            let tools = bridge.nextTurnTools(phase: .documentData, request: .init(text: chat.composer))
            #expect(tools.map(\.name) == ControlToolName.all + ["catalog_place_query"])
        }
    }

    @Test func composerKeepsDatasetSearchAndIgnoresQuotedRouteWords() {
        for query in ["Overture Places offline", "Natural Earth places offline", "roads offline",
                      "a place collection offline", "a place dataset offline", "place layers offline",
                      "“Overture Places” offline", "‘place’ offline", "a place called `offline`"] {
            let draft = "Find " + query
            #expect(!PhaseRouter.asksForPlaces(.init(text: draft)))
            #expect(CatalogComposerRoute.query(from: draft) == query)
        }
    }

    @Test func offlinePlaceTextDoesNotSearchDatasetsOrSelectAnArea() async throws {
        let document = MapDocument()
        defer { document.close() }
        let client = RecordingCatalogClient(engine: document.engine)
        let catalog = CatalogSearchModel(document: document, client: client, launcher: NotInThisBuildLauncher(),
                                         pageSize: 1)
        catalog.chooseCollection(.placeNames)
        #expect(catalog.collection == .placeNames)
        catalog.places.text = "Springfield"
        await catalog.settle()
        #expect(catalog.visibleHits.isEmpty)
        #expect(client.calls.isEmpty)
        #expect(catalog.places.page == nil)
        #expect(catalog.areaKind == .mapExtent)
        #expect(catalog.selectedDatasetId == nil)

        // An empty-text page and the local collection have the same dataset
        // request. A previously loaded cursor still belongs to datasets only.
        catalog.chooseCollection(.suggested)
        await catalog.settle()
        await catalog.waitForIndex()
        #expect(catalog.canLoadNextPage)
        let calls = client.calls.count
        catalog.apply(.init(kind: .data, value: " Place Names ", editable: true))
        #expect(catalog.collection == .placeNames)
        #expect(!catalog.canLoadNextPage)
        catalog.nextPage()
        await catalog.settle()
        #expect(catalog.visibleHits.isEmpty && client.calls.count == calls)
    }

    @Test func placeRequestsUseTheEngineWireAndRefuseFileArguments() throws {
        let extract = CatalogPlaceExtract(path: "aliases.txt", format: .aliases, edition: "2026-11-02")
        let input = try CatalogJSON.encodeText([extract])
        #expect(input.contains("geonames_aliases"))
        let request = CatalogPlaceQuery(text: "慕尼黑", sourceId: "geonames:1001")
        #expect(try CatalogJSON.encodeText(request).contains("source_id"))
        #expect(throws: (any Error).self) {
            _ = try Engine().catalogPlaceQuery(queryJson: #"{"text":"Springfield","path":"aliases.txt"}"#)
        }
    }
}
