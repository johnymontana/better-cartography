// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import MapKit
import Synchronization
import Testing

/// Counts every lookup and answers from the stub: the proof that nothing is
/// sent unless the user searches (#56).
final class SpyPlaceSearch: PlaceSearching {
    private let texts = Mutex<[String]>([])
    var requests: [String] { texts.withLock { $0 } }
    func search(_ text: String) async throws -> [PlaceCandidate] {
        texts.withLock { $0.append(text) }
        return StubPlaceSearch.jacksons(text)
    }
}

@MainActor
struct PlaceSearchTests {
    private func settled(_ model: PlaceSearchModel) async -> PlaceSearchModel.State {
        await model.settle(); return model.state
    }

    @Test func stubListsThreeJacksonsWithTypeRegionAndExtent() async throws {
        let model = PlaceSearchModel(service: StubPlaceSearch())
        model.query = "Jackson"
        model.search()
        #expect(model.state == .searching)
        guard case .results(let found) = await settled(model) else { Issue.record("\(model.state)"); return }
        #expect(found.map(\.title) == ["Jackson, WY", "Jackson, MS", "Jackson, TN"])
        for candidate in found {
            #expect(candidate.kind == "City")
            #expect(candidate.region.hasSuffix("United States"))
            #expect(candidate.bounds.west < candidate.bounds.east && candidate.bounds.south < candidate.bounds.north)
            #expect(!candidate.extentText.isEmpty && !candidate.extentText.contains("approximate"))
        }
        model.query = "Atlantis"
        model.search()
        #expect(await settled(model) == .empty)
        #expect(PlaceSearchModel.emptyText == "No places found")
    }

    @Test func noRequestWithoutTheUserSearching() async {
        let spy = SpyPlaceSearch()
        let model = PlaceSearchModel(service: spy)
        #expect(spy.requests.isEmpty, "creating the model sends nothing")
        model.query = "J"; model.query = "Ja"; model.query = "Jackson"
        await model.settle()
        #expect(spy.requests.isEmpty, "typing sends nothing")
        #expect(model.state == .idle)
        model.query = "   "
        model.search()
        await model.settle()
        #expect(spy.requests.isEmpty, "empty text sends nothing")
        model.query = "  Jackson "
        model.search()
        await model.settle()
        #expect(spy.requests == ["Jackson"], "one search, one request, only the typed text")
        #expect(PlaceSearchModel.footnote == "Searching sends the name you type to Apple Maps.")
        #expect(PlaceSearchModel.searchingText == "Searching Apple Maps…")
    }

    @Test func offlineShowsTheStatedMessage() async {
        let model = PlaceSearchModel(service: StubPlaceSearch(failure: .offline))
        model.query = "Jackson"
        model.search()
        #expect(await settled(model) == .failed("Place search unavailable offline"))
        let busy = PlaceSearchModel(service: StubPlaceSearch(failure: .throttled))
        busy.query = "Jackson"
        busy.search()
        #expect(await settled(busy) == .failed("Apple Maps is busy; try again shortly"))
    }

    @Test func mapKitErrorsMapWithoutFallback() {
        func mk(_ code: MKError.Code) -> NSError { NSError(domain: MKErrorDomain, code: Int(code.rawValue)) }
        func url(_ code: Int) -> NSError { NSError(domain: NSURLErrorDomain, code: code) }
        #expect(MapKitPlaceSearch.mapError(mk(.serverFailure)) == .offline)
        for code in [NSURLErrorNotConnectedToInternet, NSURLErrorNetworkConnectionLost, NSURLErrorCannotFindHost,
                     NSURLErrorCannotConnectToHost, NSURLErrorTimedOut, NSURLErrorDataNotAllowed] {
            #expect(MapKitPlaceSearch.mapError(url(code)) == .offline, "\(code)")
        }
        // MapKit wraps the connection failure.
        let wrapped = NSError(domain: MKErrorDomain, code: Int(MKError.Code.unknown.rawValue),
                              userInfo: [NSUnderlyingErrorKey: url(NSURLErrorNotConnectedToInternet)])
        #expect(MapKitPlaceSearch.mapError(wrapped) == .offline)
        #expect(MapKitPlaceSearch.mapError(mk(.loadingThrottled)) == .throttled)
        #expect(MapKitPlaceSearch.mapError(mk(.placemarkNotFound)) == nil, "no such place is an empty list")
        guard case .failed = MapKitPlaceSearch.mapError(mk(.decodingFailed)) else { Issue.record("decoding"); return }
        guard case .failed = MapKitPlaceSearch.mapError(url(NSURLErrorBadServerResponse)) else { Issue.record("bad response"); return }
        #expect(PlaceSearchError.offline.message == "Place search unavailable offline")
    }

    @Test func regionBecomesLonLatBounds() {
        let b = MapKitPlaceSearch.bounds(latitude: 43.48, longitude: -110.76, radiusMeters: 5_000)
        #expect(abs((b.north - b.south) / 2 - 5_000 / 111_320) < 1e-9)
        #expect(abs((b.west + b.east) / 2 + 110.76) < 1e-9 && abs((b.south + b.north) / 2 - 43.48) < 1e-9)
        // Longitude degrees shrink with latitude.
        #expect((b.east - b.west) > (b.north - b.south))
        let edge = MapKitPlaceSearch.bounds(latitude: 89.99, longitude: 179.99, radiusMeters: 50_000)
        #expect(edge.north == 90 && edge.east == 180)
        #expect(MapKitPlaceSearch.categoryName("MKPOICategoryNationalPark") == "National Park")
        #expect(MapKitPlaceSearch.categoryName("") == "Place")
    }

    @Test func choosingAPlacePlansWithItsName() async throws {
        let client = RecordingCatalogClient()
        let document = MapDocument(); defer { document.close() }
        let model = CatalogSearchModel(document: document, client: client, launcher: NotInThisBuildLauncher())
        model.select("overture.places")
        await model.settle()
        let wy = try #require(StubPlaceSearch.jacksons("Jackson").first)
        let before = client.calls.count
        model.choosePlace(wy)
        await model.settle()
        #expect(model.areaKind == .place(name: "Jackson, WY", provider: "apple_maps", bounds: wy.bounds))
        #expect(model.areaKind.title == "Jackson, WY" && model.areaKind.name == "place")
        let plans = client.calls.dropFirst(before).compactMap { if case .plan(let json) = $0 { json } else { nil } }
        #expect(plans.count == 1)
        #expect(plans.first?.contains(#""kind":"place""#) == true)
        #expect(plans.first?.contains("Jackson, WY") == true)
        let plan = try #require(model.plan)
        #expect(plan.area.bounds == wy.bounds, "frozen exactly as found")
        #expect(model.planJSON?.contains("Jackson, WY") == true)
        let rows = CatalogPlanForm.networkRows(plan)
        #expect(rows.last?.title == "Place lookup")
        #expect(rows.last?.value == "Apple Maps · the name you typed was sent when you searched; acquiring sends nothing to Apple")
        // A typed (manual) place, or another area, has no lookup row.
        model.chooseArea(.mapExtent)
        await model.settle()
        #expect(!CatalogPlanForm.networkRows(try #require(model.plan)).contains { $0.title == "Place lookup" })
        // The Swift mirror round-trips the engine's JSON.
        let kind = try CatalogJSON.decode(CatalogAreaKind.self, from: try CatalogJSON.encodeText(
            CatalogAreaKind.place(name: "Jackson, WY", provider: "manual", bounds: wy.bounds)))
        #expect(kind == .place(name: "Jackson, WY", provider: "manual", bounds: wy.bounds))
    }

    @Test func coveragePreviewOutlinesThePlace() async throws {
        let document = MapDocument(); defer { document.close() }
        _ = try document.engine.setCrs(crs: "EPSG:3857")
        document.changed()
        let preview = CatalogCoveragePreviewModel(document: document)
        let wy = try #require(StubPlaceSearch.jacksons("Jackson").first)
        preview.activate(for: .place(name: wy.title, provider: "apple_maps", bounds: wy.bounds))
        #expect(preview.renderCount == 1 && preview.error == nil)
        // A place's outline has the place's own aspect, not the map extent's.
        let extent = try #require(try document.engine.mapExtentOfLonlat(
            bounds: LonLatBounds(west: wy.bounds.west, south: wy.bounds.south, east: wy.bounds.east, north: wy.bounds.north)))
        #expect(preview.areaFraction == CatalogCoveragePreviewModel.fraction(
            areaWidth: extent.maxX - extent.minX, areaHeight: extent.maxY - extent.minY))
        let pole = CatalogGeographicBounds(west: -10, south: 80, east: 10, north: 90)
        preview.update(for: .place(name: "North Pole", provider: "apple_maps", bounds: pole))
        #expect(preview.error == "“North Pole” lies beyond the edge of the map projection")
    }

    @Test func goToPlaceIsOneUndoStep() async throws {
        let document = MapDocument(); defer { document.close() }
        _ = try document.engine.setCrs(crs: "EPSG:3857")
        document.changed()
        let before = document.engine.viewExtent()
        let revision = document.engine.revision()
        let wy = try #require(StubPlaceSearch.jacksons("Jackson").first)
        try document.goToPlace(wy, canvasSize: CGSize(width: 800, height: 600))
        #expect(document.engine.revision() == revision + 1)
        let after = document.engine.viewExtent()
        #expect(after != before)
        #expect(after.minX < -12_330_000 && after.maxX > -12_326_000, "\(after)")
        #expect(abs((after.maxX - after.minX) / (after.maxY - after.minY) - 800.0 / 600.0) < 1e-6)
        #expect(document.undoManager?.undoActionName == "Go to “Jackson, WY”")
        document.undoManager?.undo()
        for _ in 0..<200 where document.engine.viewExtent() != before { try await Task.sleep(for: .milliseconds(10)) }
        #expect(document.engine.viewExtent() == before)
        // Beyond the projection: refused, nothing changes.
        let pole = PlaceCandidate(id: "pole", title: "North Pole", kind: "Place", region: "",
                                  bounds: CatalogGeographicBounds(west: -10, south: 80, east: 10, north: 90),
                                  extentIsApproximate: true)
        let unchanged = document.engine.revision()
        #expect(throws: EngineError.self) { try document.goToPlace(pole, canvasSize: CGSize(width: 800, height: 600)) }
        #expect(document.engine.revision() == unchanged)
    }
}
