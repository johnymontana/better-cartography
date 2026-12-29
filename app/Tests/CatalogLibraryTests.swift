// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor
struct CatalogLibraryTests {
    @Test func projectReferencesRoundTripWithoutCreatingLayers() async throws {
        let engine = Engine()
        let before = try await CatalogLibraryPage.read(engine: engine, scope: "project")
        let edit = CatalogSourceEdit(operation: "save", datasetIds: ["overture.places"])
        let json = try CatalogJSON.encodeText(edit)
        #expect(try engine.catalogLibraryEdit(scope: "project", version: before.version, editJson: json))
        let after = try await CatalogLibraryPage.read(engine: engine, scope: "project")
        let item = try #require(after.items.first)
        #expect(item.datasetId == "overture.places")
        #expect(item.dependencies == 0 && item.offlineDraw == nil)
        #expect(try !engine.catalogLibraryEdit(scope: "project", version: after.version, editJson: json))
        #expect(throws: (any Error).self) {
            _ = try engine.catalogLibraryEdit(scope: "project", version: before.version, editJson: json)
        }
        let reopened = Engine()
        try reopened.loadProjectJson(json: engine.projectJson())
        let restored = try await CatalogLibraryPage.read(engine: reopened, scope: "project")
        #expect(restored.items.map(\.id) == [item.id])
        #expect(restored.items.first?.validatedAt == item.validatedAt)
        let other = try await CatalogLibraryPage.read(engine: Engine(), scope: "project")
        #expect(other.total == 0)
    }

    @Test func connectionTargetNamesOnlyTheSelectedCollection() {
        #expect(CatalogServiceTarget.url(kind: "ogc_features", baseURL: "https://example.org/api",
                                         collection: "Water stations") == "https://example.org/api/collections/Water%20stations")
        #expect(CatalogServiceTarget.url(kind: "wfs", baseURL: "https://example.org/api",
                                         collection: "fx:stations") == "https://example.org/api?typeNames=fx%3Astations")
        for kind in ["wms", "wmts"] {
            #expect(CatalogServiceTarget.url(kind: kind, baseURL: "https://example.org/ows",
                                             collection: "places") == "https://example.org/ows?SERVICE=\(kind.uppercased())&REQUEST=GetCapabilities")
        }
        for invalid in ["file:///Users/Private", "https://example.org/?key=secret", "https://secret@example.org/",
                        "https://example.org/api/keys/abc", "https://example.org/api/%74oken", "https://example.org/abc123"] {
            #expect(CatalogServiceTarget.url(kind: "ogc_features", baseURL: invalid, collection: "stations") == nil)
        }
        for name in ["..", "private/file", "%2ftoken", "token=secret", "apiKey", "secret", "unsafe?url"] {
            #expect(CatalogServiceTarget.url(kind: "ogc_features", baseURL: "https://example.org/ogcapi/v0",
                                             collection: name) == nil)
        }
    }

    @Test func browseSelectedOpensTheCheckedImageryInsteadOfTheFirstHit() async {
        let document = MapDocument()
        defer { document.close() }
        let client = RecordingCatalogClient(engine: document.engine)
        let model = CatalogSearchModel(document: document, client: client, launcher: NotInThisBuildLauncher())
        let checked = "stac.sentinel-2-l2a-01fccd95"
        model.servicesDescribed(kind: "stac", selected: checked)
        await model.settle()
        #expect(model.selectedDatasetId == checked)
    }

    @Test func reviewSavedReferenceSelectsTheExactDatasetAfterSearch() async {
        let document = MapDocument()
        defer { document.close() }
        let client = RecordingCatalogClient(engine: document.engine)
        let model = CatalogSearchModel(document: document, client: client, launcher: NotInThisBuildLauncher(),
                                       pageSize: 1)
        model.chooseFilters(CatalogSearchFilters(provider: "natural-earth"))
        await model.settle()
        #expect(model.visibleHits.count == 1 && model.canLoadNextPage)
        model.browse(.mySources)
        #expect(model.visibleHits.isEmpty && !model.canLoadNextPage)
        model.reviewSavedSource("overture.places")
        await model.settle()
        #expect(model.visibleHits.map(\.datasetId) == ["overture.places"])
        #expect(model.selectedDatasetId == "overture.places")
        #expect(model.descriptor?.id == "overture.places")
        #expect(model.plan?.datasetId == "overture.places")
        model.reviewSavedSource("overture.places")
        model.select("overture.buildings")
        await model.settle()
        #expect(model.plan?.datasetId == "overture.buildings")
    }

    @Test func folderMoveNeedsRelinkAndExplicitCopyKeepsScope() throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let folder = root.appendingPathComponent("data", isDirectory: true)
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: root) }
        let source = folder.appendingPathComponent("stations.geojson")
        try Data("{}".utf8).write(to: source)
        try fm.createSymbolicLink(at: folder.appendingPathComponent("link.geojson"), withDestinationURL: source)
        let owner = UUID().uuidString
        let copy = UUID().uuidString
        let grant = try LinkedImageGrant(url: folder, portability: "catalog-folder", documentID: owner)
        let store = LinkedImageGrantStore(directory: root.appendingPathComponent("grants", isDirectory: true))
        let provisional = try store.register(grant)
        store.discardUncommitted(provisional, documentID: owner)
        #expect(store.grant(provisional, documentID: owner) == nil)
        #expect(fm.fileExists(atPath: source.path))
        let token = try store.register(grant)
        #expect(throws: (any Error).self) { _ = try CatalogFolderAccess(grant: grant, documentID: copy) }
        let scan = try CatalogFolderAccess(grant: grant, documentID: owner).scan()
        #expect(scan.files.map(\.name) == ["stations.geojson"])
        try store.copyGrants([token], from: owner, to: copy)
        let fork = try #require(store.grant(token, documentID: copy))
        #expect(try CatalogFolderAccess(grant: fork, documentID: copy).scan().files == scan.files)
        let moved = root.appendingPathComponent("moved", isDirectory: true)
        try fm.moveItem(at: folder, to: moved)
        #expect(throws: (any Error).self) { _ = try CatalogFolderAccess(grant: grant, documentID: owner) }
        let repaired = try LinkedImageGrant(url: moved, portability: "catalog-folder", documentID: owner)
        #expect(try CatalogFolderAccess(grant: repaired, documentID: owner).scan().files == scan.files)
        #expect(try Data(contentsOf: moved.appendingPathComponent("stations.geojson")) == Data("{}".utf8))
    }
}
