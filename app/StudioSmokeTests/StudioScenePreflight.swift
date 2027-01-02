// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Only the private copy of the public USGS fixture. The test accepts
    /// a resolution warning, never a transfer of data or a rights decision.
    @MainActor
    func checkScenePreflight(_ sample: StudioSample, scene: String, view: String, camera: SceneCamera) async throws {
        try setLandmarkStudyCrop(sample.document, scene: scene, view: view)
        let document = sample.document, host = sample.controller, engine = document.engine
        let history = try XCTUnwrap(document.undoManager), owner = engine.documentLifecycleControl()
        @MainActor func step<T>(_ body: () -> T) -> T {
            let events = history.groupsByEvent
            history.groupsByEvent = false
            history.beginUndoGrouping()
            defer { history.endUndoGrouping(); history.groupsByEvent = events }
            return body()
        }
        @MainActor func edit(_ body: (Engine) throws -> Bool) -> Bool {
            step {
                document.performScopedEngineEdit("Prepare lake review", expectedHistory: owner,
                    onError: { XCTFail(String(describing: $0)) }) { engine, _ in try body(engine) }
            }
        }
        @MainActor func wait(_ name: String, until predicate: () -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(60)
            while !predicate(), ContinuousClock.now < deadline { try await sample.settle() }
            guard predicate() else { throw EngineError.Failed(message: "Timed out waiting for \(name).") }
        }
        @MainActor func close() async throws {
            try await wait("sheet dismissal") { sample.window.attachedSheet == nil }
            try await sample.settle()
        }
        let catalog = try engine.sceneFeatures(sceneId: scene)
        let layer = try XCTUnwrap(catalog.candidates.first { $0.name == "Lakes" })
        if let existing = catalog.features.first(where: { $0.layerId == layer.layerId && $0.key == "Leigh Lake" }) {
            if !existing.visible {
                XCTAssertTrue(edit { try $0.editSceneFeature(sceneId: scene,
                    edit: .visible(featureId: existing.featureId, visible: true), expectedRevision: $0.revision()) })
            }
        } else {
            let add = SceneFeatureAction.add(layerId: layer.layerId, keyColumn: "name", key: "Leigh Lake", height: .ground)
            XCTAssertTrue(edit { try $0.editSceneFeature(sceneId: scene, edit: add, expectedRevision: $0.revision()) })
        }
        let lake = try XCTUnwrap(try engine.sceneFeatures(sceneId: scene).features.first {
            $0.layerId == layer.layerId && $0.key == "Leigh Lake"
        })
        sample.window.makeKeyAndOrderFront(nil)
        try await sample.resize(1320, 854)
        host.layoutPreferenceChanged(enabled: true)
        host.showLayout()
        XCTAssertTrue(host.isLayoutVisible && host.switchStudio(to: .drawing))
        let model = try XCTUnwrap(host.layoutWorkspace?.model)
        if host.overlay != nil { host.dismissOverlay() }
        model.guidesVisible = false
        let page = try XCTUnwrap(step { model.addPage(LayoutPageSpec(name: "Lake review", sizePt: [864, 576])) })
        let placement = TerrainPlacement(origin: try XCTUnwrap(model.gestureOrigin()), scene: scene, view: view, map: nil)
        let box = CGRect(x: 36, y: 36, width: 792, height: 504)
        let id = try XCTUnwrap(step { model.addTerrainFrame(placement, rect: box) })
        model.fitPage()
        let original = try engine.artTerrainFrameGet(artId: id)
        if original.pose?.camera != camera {
            XCTAssertTrue(step { model.setTerrainFrame(original, camera: camera, action: "Show Leigh Lake") })
        }
        model.reviewLettering()
        let lettering = try XCTUnwrap(model.lettering)
        try await wait("label suggestions") { !lettering.loading }
        let suggested = try XCTUnwrap(lettering.report?.labels.first { $0.featureId == lake.featureId })
        lettering.select(suggested.selectionID)
        XCTAssertEqual(suggested.visibility, .clear)
        XCTAssertTrue(step { lettering.commit(.pin, in: model) }, lettering.error ?? "Pin failed")
        try await wait("pin") { !lettering.loading }
        let labelID = try XCTUnwrap(lettering.selected?.id)
        XCTAssertTrue(step { lettering.commit(.approve, in: model) }, lettering.error ?? "Approval failed")
        try await wait("approved leader") { !lettering.loading }
        XCTAssertTrue(lettering.selected?.approved == true)
        model.lettering = nil
        try await close()
        var west = camera
        west.headingDeg = 90
        let pinned = try engine.artTerrainFrameGet(artId: id)
        XCTAssertTrue(step { model.setTerrainFrame(pinned, camera: west, action: "Look east") })
        host.requireTerrainFeatures(nil)
        let requirements = try XCTUnwrap(model.terrainReview)
        requirements.require(lake, selected: true)
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: id).requiredFeatureIds, [])
        XCTAssertTrue(step { requirements.saveRequirements(in: model) })
        try await close()
        let required = try engine.artTerrainFrameGet(artId: id)
        XCTAssertEqual(required.pose?.camera, west)
        XCTAssertEqual(required.requiredFeatureIds, [lake.featureId])

        let drawing = document.printReview
        drawing.request.profile = "proof"
        XCTAssertTrue(model.selectInspectorTab(.preflight))
        if host.overlay != .inspector { host.toggleInspector(nil) }
        @MainActor func checkDrawing() async throws -> PrintPreflightReview.Result {
            let key = drawing.key(document)
            await drawing.refresh(document, for: key)
            let result = try XCTUnwrap(drawing.result, drawing.error ?? "No Drawing Board findings")
            XCTAssertEqual(result.key, key)
            return result
        }
        let blocked = try await checkDrawing()
        XCTAssertTrue(blocked.report.findings.contains { $0.previewOnly && $0.severity == "error" })
        let hidden = try XCTUnwrap(blocked.report.findings.first {
            $0.terrainLink?.action == .cameras && $0.terrainLink?.featureID == lake.featureId && $0.target.artID == id
        })
        XCTAssertEqual(hidden.severity, "error")
        XCTAssertFalse(blocked.report.isAccepted(hidden))
        try await wait("terrain draft") { model.pageTerrain.ready == model.terrainKey }
        try await sample.capture("terrain-preflight-drawing")
        XCTAssertTrue(host.switchStudio(to: .proof))
        let session = try XCTUnwrap(host.studio.review)
        XCTAssertEqual(session.pageID, page.id)
        session.printReview = true
        session.showPreflight = true
        try await wait("Proof Room findings") { session.check?.report != nil || session.check?.review.error != nil }
        let check = try XCTUnwrap(session.check)
        let delivery = try XCTUnwrap(check.report, check.review.error ?? "No delivery report")
        XCTAssertNotNil(delivery.gate)
        XCTAssertEqual(delivery.preflight.revision, blocked.report.revision)
        let rows = delivery.preflight.findings
        XCTAssertEqual(rows.map(\.code), blocked.report.findings.map(\.code))
        XCTAssertEqual(rows.map(\.severity), blocked.report.findings.map(\.severity))
        XCTAssertEqual(rows.map(\.target), blocked.report.findings.map(\.target))
        XCTAssertEqual(rows.map(\.evidence), blocked.report.findings.map(\.evidence))
        let hiddenRow = try XCTUnwrap(rows.firstIndex { $0.terrainLink == hidden.terrainLink && $0.target.artID == id })
        check.select(hiddenRow)
        try await sample.settle()
        try await sample.capture("terrain-preflight-proof")

        // Navigate by label ID, then restore the parked Proof Room cursor.
        let labelRow = try XCTUnwrap(rows.firstIndex {
            $0.terrainLink?.action == .lettering && $0.terrainLink?.labelID == labelID
        })
        check.select(labelRow)
        model.locateForPrint(session, source: false, followAction: true)
        let linked = try XCTUnwrap(model.lettering, model.errorMessage ?? "Expected a label link")
        try await wait("label target") { !linked.loading }
        XCTAssertEqual(linked.selected?.id, labelID)
        XCTAssertEqual(linked.selected?.visibility, .occluded)
        XCTAssertFalse(linked.selected?.canApprove == true)
        model.lettering = nil
        try await close()
        model.resumePreflight()
        let returned = try XCTUnwrap(host.studio.review)
        try await wait("parked review") { returned.check?.report != nil }
        XCTAssertTrue(returned.check === check)
        check.select(hiddenRow)
        model.locateForPrint(returned, source: false, followAction: true)
        XCTAssertEqual(model.selectedTerrainItem?.id, id)
        let comparison = try XCTUnwrap(model.terrainReview, model.errorMessage ?? "Expected a camera link")
        try await wait("comparison") { !comparison.running }
        let east = try XCTUnwrap(comparison.result?.candidates.first {
            $0.camera.headingDeg == 270 && $0.status(for: lake.featureId) == .clear
        })
        comparison.choice = east.name
        XCTAssertTrue(step { comparison.apply(in: model) })
        try await close()
        let clear = try await checkDrawing()
        XCTAssertFalse(clear.report.findings.contains { $0.target.artID == id && $0.terrainLink?.action == .cameras })
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: id).requiredFeatureIds, [lake.featureId])
        let warning = try XCTUnwrap(clear.report.findings.firstIndex {
            $0.target.artID == id && $0.code == "TERRAIN-05" && $0.severity == "warning"
        })
        let receipt = try XCTUnwrap(clear.report.findings[warning].evidence["approval_fingerprint"]?.stringValue)
        await drawing.accept(warning, from: clear, in: document)
        let accepted = try XCTUnwrap(drawing.result)
        XCTAssertTrue(accepted.report.isAccepted(clear.report.findings[warning]), drawing.error ?? "Acceptance failed")
        XCTAssertTrue(edit { try $0.setSceneAppearance(sceneId: scene, palette: "alpine", shaded: true,
            waterLayerId: layer.layerId, waterVisible: false, expectedRevision: $0.revision()) })
        let revised = try await checkDrawing()
        let changed = try XCTUnwrap(revised.report.findings.first { $0.target.artID == id && $0.code == "TERRAIN-05" })
        XCTAssertNotEqual(try XCTUnwrap(changed.evidence["approval_fingerprint"]?.stringValue), receipt)
        XCTAssertFalse(revised.report.isAccepted(changed))
        model.resumePreflight()
        let current = try XCTUnwrap(host.studio.review)
        try await wait("updated findings") { current.check?.report?.preflight.revision == revised.report.revision }
        let updated = try XCTUnwrap(current.check?.report)
        check.select(try XCTUnwrap(updated.preflight.findings.firstIndex { $0.target.artID == id && $0.code == "TERRAIN-05" }))
        try await sample.settle()
        try await sample.capture("terrain-preflight-rechecked")

        XCTAssertTrue(host.switchStudio(to: .drawing))
        model.requireFeatures()
        let removal = try XCTUnwrap(model.terrainReview)
        removal.require(lake, selected: false)
        XCTAssertTrue(step { removal.saveRequirements(in: model) })
        try await close()
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: id).requiredFeatureIds, [])
        history.undo()
        try await document.synchronizeAgentContext(attachSelection: false)
        XCTAssertEqual(try engine.artTerrainFrameGet(artId: id).requiredFeatureIds, [lake.featureId])

        // Only a separate plan frame is eligible for georeferencing.
        let plan = try XCTUnwrap(step { model.addMapFrame() })
        let raster = PageExportRunner(engine: engine, documentName: "Lake", directory: nil, preflight: {})
        await raster.loadGeometry()
        XCTAssertNil(raster.frameProblem)
        XCTAssertTrue(raster.frameTargets.contains { $0.frame_id == plan && $0.visible })
        XCTAssertFalse(raster.frameTargets.contains { $0.frame_id == id })
    }
}
