// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

private struct EmptyStudioStore: CatalogSecretStore {
    func profiles() throws -> [CatalogConnectionProfile] { [] }
    func secret(profileId: String) throws -> String? { nil }
    func save(_ profile: CatalogConnectionProfile, secret: String) throws { XCTFail("Unexpected key write") }
    func remove(profileId: String) throws { XCTFail("Unexpected key removal") }
}

extension StudioSmokeTests {
    @MainActor
    func testStudioProviders() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        try await sample.resize(800, 500)
        let revision = doc.engine.revision()
        let presenter = try XCTUnwrap(sample.window.contentViewController)
        let existing = Set(doc.engine.jobList().filter { $0.operationId?.hasPrefix("catalog.") == true }.map(\.id))

        func capture(_ name: String) async throws {
            try await sample.settle()
            let sheet = try XCTUnwrap(sample.window.attachedSheet)
            try await sample.settle()
            XCTAssertTrue(sheet.screen?.visibleFrame.contains(sheet.frame) == true)
            XCTAssertLessThanOrEqual(sheet.frame.width, sample.window.frame.width)
            XCTAssertLessThanOrEqual(sheet.frame.height, sample.window.frame.height)
            let image = try await StudioWindowCapture.capture(sheet)
            let data = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try data.write(to: sample.output.appending(path: "studio-\(name).png"), options: .withoutOverwriting)
            let host = try XCTUnwrap(sheet.contentViewController)
            host.dismiss(nil)
            try await sample.settle()
            XCTAssertNil(sample.window.attachedSheet)
            XCTAssertEqual(doc.engine.revision(), revision)
            XCTAssertEqual(doc.state.selectedLayerID, sample.rivers)
        }

        func show<Content: View>(_ content: Content) {
            let host = NSHostingController(rootView: content)
            host.sizingOptions = .preferredContentSize
            presenter.presentAsSheet(host)
        }

        doc.addTileLayer(nil)
        try await capture("tiles")
        doc.addRasterURL(nil)
        try await capture("remote-raster")
        let engine = Engine()
        try engine.setCatalogFixtureBaseUrl(url: "http://127.0.0.1:9")
        let request = try CatalogJSON.encodeText(CatalogPlanRequest(datasetId: "fixture.places_keyed", area: .mapExtent))
        let json = try engine.catalogPlan(requestJson: request)
        let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: json)
        XCTAssertTrue(plan.blockers.contains(.credentialMissing(providerProfile: "fixture")))
        show(CatalogConnectSheet(providerProfile: "fixture", destinationHost: plan.destination.destinationHost,
                                 datasetTitle: plan.title, engine: engine, connections: CatalogConnections(store: EmptyStudioStore())) { XCTFail("Unexpected connection") })
        try await capture("connect")
        let review = CatalogSourceReview()
        show(CatalogServiceSheet(document: doc, local: .constant(nil), review: review) { _, _ in XCTFail("Unexpected service") })
        try await capture("service")
        XCTAssertNil(review.control)
        XCTAssertNil(review.report)
        XCTAssertTrue(review.url.isEmpty)
        show(CatalogServiceLicenceSheet(datasetTitle: "Fixture relief", destinationHost: "example.org",
                                       releaseId: plan.release.id, advertised: "Example terms for this test", offersStorage: true) { _, _, _, _, _ in
            XCTFail("Unexpected licence")
            return "No licence was requested."
        })
        try await capture("licence")
        XCTAssertEqual(try engine.catalogPlan(requestJson: request), json)
        XCTAssertTrue(engine.jobList().isEmpty)
        XCTAssertEqual(Set(doc.engine.jobList().filter { $0.operationId?.hasPrefix("catalog.") == true }.map(\.id)), existing)
    }
}
