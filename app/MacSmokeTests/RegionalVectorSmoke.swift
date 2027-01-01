// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension LocalCoverSmoke {
    @MainActor
    func reviewRegionalVector(journey: Journey, term: String, id: String, credit: String, filter: String) async throws {
        let failures = testRun?.failureCount
        let fixture = id == "linz.rivers-50327" ? "a synthetic river export" : "the bundled single-feature extract"
        try journey.log("Checking \(id) with \(fixture).")
        let package = journey.root.appending(path: "\(id).bcarto", directoryHint: .isDirectory)
        let saved = try await saveRegionalVector(term: term, id: id, package: package)
        let engine = Engine()
        try engine.openPackage(path: package.path)
        XCTAssertEqual(engine.listLayers().map(\.id), [saved.layerId])
        let json = try XCTUnwrap(engine.layerSource(layerId: saved.layerId))
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: json)
        XCTAssertEqual(report.snapshot, saved.snapshot)
        XCTAssertEqual(report.rights?.printing, .conditional)
        XCTAssertEqual(report.rights?.redistribution, .unknown)
        let printed = try XCTUnwrap(report.attributionText)
        XCTAssertTrue(printed.contains(credit), id)
        let query = TableQuery(offset: 0, limit: 1, sort: nil, filter: filter)
        XCTAssertEqual(try engine.queryTable(layerId: saved.layerId, query: query).total, 1, id)
        try await exportRegionalVector(engine, report: report, credit: printed,
                                       to: journey.root.appending(path: "\(id).svg"))
        if failures == testRun?.failureCount {
            try journey.log("Reopened \(id) offline, refused uncredited printing and verified the credited vector SVG.")
        }
    }

    @MainActor
    private func saveRegionalVector(term: String, id: String, package: URL) async throws -> CatalogLayerSourceReport {
        let map = MapDocument()
        defer { map.close() }
        let engine = map.engine
        _ = try engine.setCrs(crs: "EPSG:4326")
        map.changed()
        let match = try CatalogRegionSource.lookup(term, in: engine)
        let item = try XCTUnwrap(match.datasetId == id ? match : nil, "Unexpected regional distribution for \(term)")
        XCTAssertEqual(item.terms, "CC BY 4.0")
        let before = engine.revision()
        XCTAssertThrowsError(try engine.prepareRegion(datasetId: id, path: "metadata.html", control: .init()))
        var input: URL?
        if id == "linz.rivers-50327" {
            let verified = try CatalogRegionSource.lookup("LINZ layer 50327 version 448226", in: engine)
            XCTAssertEqual(verified.datasetId, id)
            XCTAssertThrowsError(try CatalogRegionSource.lookup("LINZ layer 448226", in: engine))
            XCTAssertThrowsError(try engine.prepareRegion(datasetId: id, path: nil, control: .init()))
            // Synthetic line with the same required fields as a user-selected LINZ export.
            let url = package.deletingLastPathComponent().appending(path: "synthetic-linz.geojson")
            let line = """
            {"type":"FeatureCollection","features":[{"type":"Feature","properties":{"t50_fid":1},
             "geometry":{"type":"LineString","coordinates":[[174.71,-41.1],[174.72,-41.11]]}}]}
            """
            try Data(line.utf8).write(to: url, options: .withoutOverwriting)
            input = url
        }
        XCTAssertTrue(engine.listLayers().isEmpty)
        XCTAssertEqual(engine.revision(), before)
        let layer = try await item.addVector(to: map, from: input, control: .init())
        XCTAssertEqual(map.state.layers.map(\.id), [layer])
        let source = try XCTUnwrap(engine.layerSource(layerId: layer))
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: source)
        let snapshot = report.snapshot
        XCTAssertEqual(snapshot.datasetId, id)
        XCTAssertEqual(snapshot.release.id, item.edition)
        XCTAssertEqual(snapshot.requestedDetail, item.delivery)
        XCTAssertEqual(snapshot.requestedArea.sourceCrs, "EPSG:4326")
        XCTAssertEqual(snapshot.deliveredCount, 1)
        XCTAssertEqual(snapshot.credential, .none)
        XCTAssertEqual(snapshot.licence.attribution, item.credit)
        XCTAssertEqual(report.attributionText, item.credit)
        let bounds = try XCTUnwrap(snapshot.deliveredArea)
        XCTAssertTrue(bounds.west >= item.bounds.west && bounds.east <= item.bounds.east
                      && bounds.south >= item.bounds.south && bounds.north <= item.bounds.north)
        try engine.savePackage(path: package.path)
        if let input { try FileManager.default.removeItem(at: input) }
        return report
    }

    @MainActor
    private func exportRegionalVector(_ engine: Engine, report: CatalogLayerSourceReport,
                                      credit: String, to url: URL) async throws {
        let bounds = try XCTUnwrap(report.snapshot.deliveredArea)
        let page = try engine.pageAdd(specJson: #"{"size_pt":[960,1008]}"#)
        let pageID = try JSONDecoder().decode(LayoutPageSummary.self, from: Data(page.utf8)).id
        let frame = try engine.artAddFrame(pageId: pageID, specJson: #"{"at_pt":[24,24],"size_pt":[912,392]}"#)
        let frameID = try JSONDecoder().decode(LayoutArtItem.self, from: Data(frame.utf8)).id
        let patch = try CatalogJSON.encodeText(["fit_extent": [bounds.west, bounds.south, bounds.east, bounds.north]])
        XCTAssertTrue(try engine.artFrameSet(artId: frameID, patchJson: patch))
        try await checkRegionalSVG(engine, page: pageID, id: report.snapshot.datasetId, credit: credit, url: url)
    }
}
