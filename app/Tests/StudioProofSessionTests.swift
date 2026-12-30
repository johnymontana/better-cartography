// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI
import Testing

@MainActor
struct StudioProofSessionTests {
    @Test func disabledLayoutDoesNotExposeExistingPages() {
        let session = StudioProofSession(origin: .workbench, pageID: nil, frame: nil,
                                         layoutAvailable: false, mapSize: .zero)
        session.choose("unavailable")
        #expect(session.pageID == nil)
        session.zoom(true, page: nil)
        #expect(session.mapCamera.zoom == 1.5)
        session.fit()
        #expect(session.mapCamera == ProofMapCamera())
    }

    @Test func exactTargetCanReachInsideACornerAtFullZoom() {
        let session = StudioProofSession(origin: .workbench, pageID: nil, frame: nil,
                                         layoutAvailable: false, mapSize: CGSize(width: 800, height: 500))
        session.mapCamera = ProofMapCamera(zoom: 16)
        let point = CGPoint(x: 0.1, y: 0.1)
        session.inspect(point, page: nil, preserveZoom: true)
        #expect(session.mapCamera.zoom == 16 && session.mapCamera.center == point)
    }

    @Test func mapRegionIsNorthUpAndCannotLeaveTheOriginalExtent() {
        let bounds = ViewExtent(minX: -30, minY: 40, maxX: 90, maxY: 100)
        let view = ProofMapCamera(zoom: 2, center: .zero).region(bounds)
        #expect(view.minX == -30 && view.maxX == 30)
        #expect(view.minY == 70 && view.maxY == 100)
        let far = ProofMapCamera(zoom: 512, center: .init(x: 90, y: 85))
        #expect(far.zoom == 16 && far.region(bounds).maxX == bounds.maxX)
        #expect(far.region(bounds).minY == bounds.minY)
    }

    @Test func cancellingADragIgnoresTheRestOfThatGesture() {
        let session = StudioProofSession(origin: .workbench, pageID: nil, frame: nil, layoutAvailable: true,
                                         mapSize: CGSize(width: 800, height: 400))
        session.size = session.mapSize
        session.zoom(true, page: nil)
        let before = session.mapCamera
        let delta = CGSize(width: 50, height: 30)
        session.pan(by: delta, page: nil)
        #expect(session.mapCamera != before)
        #expect(session.cancelPan())
        session.pan(by: delta, page: nil)
        #expect(session.mapCamera == before)
        session.endPan()
        session.pan(by: delta, page: nil)
        #expect(session.mapCamera != before)
    }

    @Test func navigatorAndFitDoNotLoseTheReturnTarget() {
        let session = StudioProofSession(origin: .drawing, pageID: "two", frame: "Inset",
                                         layoutAvailable: true, mapSize: .zero)
        session.pageCamera = .init(zoom: 1.25, pan: .init(width: 45, height: 3))
        session.choose("one")
        #expect(session.pageCamera.isFit)
        #expect(session.pageID == "one" && session.entryPage == "two")
        #expect(session.frame == "Inset" && session.origin == .drawing)
        session.setLayoutAvailable(false)
        #expect(session.pageID == nil && !session.layoutAvailable)
    }
}
