// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

/// Only the public metadata reply is replayed. The app requests a real plan
/// for a profile name, without saving any account or granting paid access.
private struct LandsatReview: CatalogEngineClient, CatalogAcquisitionLauncher {
    let engine: Engine
    let reply: String
    static let profile = "offline-survey"

    func catalogSearch(requestJson: String) throws -> String {
        try engine.catalogSearch(requestJson: requestJson)
    }
    func catalogDescribe(datasetId: String) throws -> String {
        try engine.catalogDescribe(datasetId: datasetId)
    }
    func catalogPlan(requestJson: String) throws -> String {
        var request = try CatalogJSON.decode(CatalogPlanRequest.self, from: requestJson)
        request.credential = .profile(profileId: Self.profile)
        return try engine.catalogPlan(requestJson: CatalogJSON.encodeText(request))
    }
    func catalogStacSearch(requestJson: String, control: ServiceDescribeControl) throws -> String { reply }
    func catalogSceneRead(requestJson: String, control: ServiceDescribeControl) throws -> String { throw refusal }
    func catalogDescribeService(url: String, control: ServiceDescribeControl) throws -> String { throw refusal }
    func catalogSetServiceLicence(requestJson: String) throws -> String { throw refusal }

    var availability: CatalogAcquisitionAvailability { .available }
    private var refusal: EngineError { .Failed(message: "The recorded scene is for offline review only.") }
    func run(planJson: String, planId: String) throws -> String {
        XCTFail("A Landsat plan needs explicit payer approval")
        throw refusal
    }
    func runApproved(planJson: String, planId: String, awsPayer: String) throws -> String {
        XCTFail("The test never approved the current payer and scene")
        throw refusal
    }
}

extension Journey {
    func reviewRecordedLandsat(in window: NSWindow) async throws {
        let document = MapDocument()
        defer { document.close() }
        let before = document.engine.revision()
        let reply = try String(contentsOf: root.appending(path: "landsat-review.json"), encoding: .utf8)
        let client = LandsatReview(engine: document.engine, reply: reply)
        let model = CatalogSearchModel(document: document, client: client, launcher: client)
        model.select(CatalogStac.landsatID)
        model.chooseArea(.typedBounds(bounds: .init(west: -105.3, south: 40, east: -105.28, north: 40.02)))
        await model.settle()
        let dates = "2026-12-27T00:00:00Z/2026-12-27T23:59:59Z"
        model.setSceneDates(dates)
        await model.settle()
        XCTAssertNil(model.sceneSearch)
        XCTAssertFalse(model.canAdd)
        model.findScenes()
        await model.settle()
        let scene = try XCTUnwrap(model.sceneSearch?.candidates.first, model.sceneSearchError ?? "Missing scene")
        XCTAssertEqual(scene.itemId, "LC09_L2SP_033032_20261227_02_T1")
        XCTAssertEqual(scene.datetime, "2026-12-27T17:37:29.618441Z")
        model.toggleScene(scene.itemId)
        await model.settle()
        let plan = try XCTUnwrap(model.plan, model.planError ?? "Missing Landsat plan")
        XCTAssertTrue(model.canAdd, model.addDisabledReason ?? "Review Add is disabled")
        XCTAssertEqual(plan.serviceOptions?.imagery?.scenes, [scene.itemId])
        XCTAssertEqual(plan.serviceOptions?.imagery?.datetime, dates)
        let scope = try XCTUnwrap(plan.connectionScope)
        XCTAssertEqual(scope.cost, "aws_requester_pays")
        XCTAssertEqual(scope.profileId, LandsatReview.profile)
        XCTAssertEqual(scope.destinationHost, plan.destination.destinationHost)
        XCTAssertEqual(plan.destination.destinationHost, "usgs-landsat.s3.us-west-2.amazonaws.com")

        let review = VStack(alignment: .leading) {
            Text("Offline review · Recorded Boulder scene · No AWS access").font(.headline)
            Text("Payer profile · \(scope.profileId)     Destination · \(scope.destinationHost)")
                .font(.callout.monospaced())
            HStack(alignment: .top) {
                CatalogStacScenePicker(model: model)
                CatalogPlanInspector(model: model)
            }
            CatalogActionBar(model: model)
        }.padding().frame(width: 1080, height: 800)
        let panel = NSWindow(contentViewController: NSHostingController(rootView: review))
        window.beginSheet(panel, completionHandler: nil)
        defer { window.endSheet(panel) }
        try await wait("Landsat payer review") { panel.isVisible }
        try await Task.sleep(for: .milliseconds(300))
        try capture(panel, "catalog-landsat-review")

        XCTAssertNil(model.add())
        XCTAssertNotNil(model.addError)
        var stale = plan
        stale.connectionScope?.profileId = "another-payer"
        XCTAssertNil(model.add(approvedPlan: stale))
        XCTAssertNil(model.sceneRead)
        XCTAssertTrue(model.scenePreviews.isEmpty)
        XCTAssertTrue(document.engine.jobList().isEmpty)
        XCTAssertEqual(document.engine.revision(), before)
    }
}
