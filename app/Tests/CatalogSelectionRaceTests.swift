// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// Holds the plan of one dataset and the describe of another until released,
/// so a stale plan reply arrives after the selection moved on.
final class GatedCatalogClient: CatalogEngineClient {
    private let engine = Engine()
    let heldPlan: String, heldDescribe: String
    let planEntered = DispatchSemaphore(value: 0), releasePlan = DispatchSemaphore(value: 0)
    let planReturned = DispatchSemaphore(value: 0), releaseDescribe = DispatchSemaphore(value: 0)
    init(holdPlanOf: String, holdDescribeOf: String) { heldPlan = holdPlanOf; heldDescribe = holdDescribeOf }

    func catalogSearch(requestJson: String) throws -> String { try engine.catalogSearch(requestJson: requestJson) }
    func catalogDescribe(datasetId: String) throws -> String {
        if datasetId == heldDescribe { releaseDescribe.wait() }
        return try engine.catalogDescribe(datasetId: datasetId)
    }
    func catalogPlan(requestJson: String) throws -> String {
        let reply = try engine.catalogPlan(requestJson: requestJson)
        if requestJson.contains(#""dataset_id":"\#(heldPlan)""#) {
            planEntered.signal(); releasePlan.wait(); planReturned.signal()
        }
        return reply
    }
    func catalogDescribeService(url: String, control: ServiceDescribeControl) throws -> String {
        try engine.catalogDescribeService(url: url, control: control)
    }
    func catalogSetServiceLicence(requestJson: String) throws -> String {
        try engine.catalogSetServiceLicence(requestJson: requestJson)
    }
    func catalogStacSearch(requestJson: String, control: ServiceDescribeControl) throws -> String {
        try engine.catalogStacSearch(requestJson: requestJson, control: control)
    }
    func catalogSceneRead(requestJson: String, control: ServiceDescribeControl) throws -> String {
        throw EngineError.Failed(message: "Pixel reads are not part of the selection test.")
    }
}

/// A synchronous wait, called from a detached task's synchronous body.
private func block(on semaphore: DispatchSemaphore) { semaphore.wait() }

@MainActor
struct CatalogSelectionRaceTests {
    @Test func coverageCoalescesPendingAreasAndRetriesOnlyAfterReopening() async throws {
        let document = MapDocument()
        defer { document.close() }
        func area(_ west: Double) -> CatalogAreaKind {
            .currentView(extent: CatalogBbox(minX: west, minY: 34, maxX: west + 1, maxY: 35))
        }
        var started: CheckedContinuation<Void, Never>?
        var finish: CheckedContinuation<Void, Never>?
        var rendered: [Double] = []
        let preview = CatalogCoveragePreviewModel(document: document) { view in
            let extent = try #require(view)
            rendered.append(extent.minX)
            if rendered.count == 1 {
                await withCheckedContinuation { continuation in
                    finish = continuation
                    started?.resume()
                }
                throw CocoaError(.fileReadUnknown)
            }
            if rendered.count == 2 { return Data() }
            return try document.engine.renderMapPng(width: 96, height: 50, extent: extent)
        }
        await withCheckedContinuation { continuation in
            started = continuation
            preview.activate(for: area(-103))
        }
        preview.update(for: area(-102))
        preview.update(for: area(-101))
        finish?.resume()
        await preview.settle()
        #expect(rendered == [-103, -101])
        #expect(preview.image == nil)
        #expect(preview.error == "The map preview could not be displayed.")
        preview.update(for: area(-101))
        #expect(preview.renderCount == 3)
        preview.deactivate()
        preview.activate(for: area(-101))
        await preview.settle()
        #expect(rendered == [-103, -101, -101])
        #expect(preview.image != nil && preview.error == nil)
        preview.deactivate()
        preview.activate(for: area(-101))
        #expect(preview.renderCount == 4)
    }

    /// Review of #807: select A, A's plan in flight, select B (slow
    /// describe), A's plan returns. It must not show (or hand Add) A's plan
    /// under B's selection.
    @Test func previousDatasetsPlanNeverAppliesUnderANewSelection() async throws {
        let client = GatedCatalogClient(holdPlanOf: "overture.buildings", holdDescribeOf: "overture.land_cover")
        let document = MapDocument()
        defer { document.close() }
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: client, launcher: launcher)
        model.select("overture.buildings")
        let entered = client.planEntered
        await Task.detached { block(on: entered) }.value
        #expect(model.isPlanning)

        model.select("overture.land_cover")
        #expect(model.plan == nil && !model.isPlanning)
        client.releasePlan.signal()
        let returned = client.planReturned
        await Task.detached { block(on: returned) }.value
        // Let A's task resume on the main actor and (not) apply its reply.
        for _ in 0..<20 { await Task.yield(); try await Task.sleep(for: .milliseconds(5)) }
        #expect(model.selectedDatasetId == "overture.land_cover")
        #expect(model.plan == nil && model.planJSON == nil && !model.isPlanning)
        #expect(!model.canAdd && model.add() == nil)
        #expect(launcher.planJSONs.isEmpty)

        client.releaseDescribe.signal()
        await model.settle()
        #expect(model.descriptor?.id == "overture.land_cover")
        #expect(model.plan?.datasetId == "overture.land_cover")
    }

    /// A hidden catalog neither searches, plans nor renders its preview on a
    /// document change; showing it again catches up.
    @Test func hiddenCatalogDoesNoWorkOnDocumentChanges() async throws {
        let document = MapDocument()
        defer { document.close() }
        let client = RecordingCatalogClient(engine: document.engine)
        let model = CatalogSearchModel(document: document, client: client, launcher: NotInThisBuildLauncher())
        let preview = CatalogCoveragePreviewModel(document: document)
        model.isActive = true
        model.search()
        await model.settle()
        model.select("overture.buildings")
        await model.settle()
        let calls = client.calls.count
        let frozen = try #require(model.plan?.area.frozenAtRevision)
        model.isActive = false
        preview.deactivate()
        // A real document change while hidden (the plan is now stale).
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let source = directory.appendingPathComponent("river.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        document.importFile(at: source)
        #expect(document.engine.revision() != frozen)
        model.documentChanged()
        preview.update(for: model.areaKind)
        await model.settle()
        #expect(client.calls.count == calls)
        #expect(preview.renderCount == 0)

        // Shown again: it plans at the new revision and renders once.
        model.isActive = true
        model.documentChanged()
        preview.activate(for: model.areaKind)
        #expect(preview.renderCount == 1)
        // An unchanged document and area renders nothing more.
        preview.update(for: model.areaKind)
        #expect(preview.renderCount == 1)
        await model.settle()
        #expect(client.calls.count > calls)
        #expect(model.plan?.area.frozenAtRevision == document.engine.revision())

        // Never show the previous geography beneath a newly chosen outline.
        // Check synchronously, before the second render can return.
        await preview.settle()
        _ = try #require(preview.image)
        let bounds = CatalogBbox(minX: -1, minY: -2, maxX: 3, maxY: 4)
        preview.update(for: .currentView(extent: bounds))
        #expect(preview.image == nil && preview.error == nil)
        #expect(preview.renderCount == 2)
        await preview.settle()
        _ = try #require(preview.image)
        preview.update(for: .currentView(extent: bounds))
        #expect(preview.image != nil && preview.renderCount == 2)
    }
}
