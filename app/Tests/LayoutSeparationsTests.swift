// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct LayoutSeparationsTests {
    @Test func aPlateMaskIsPresentationOnlyAndOldFramesAreNeverReused() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let model = LayoutWorkspaceModel(document: doc)
        _ = try #require(model.addPage(.a4, landscape: false))
        try #require(model.addRectangle())
        let original = try doc.engine.projectJson()
        let plates = doc.proof.plates
        #expect(model.plateRequest == nil)
        plates.visible = true
        await plates.refresh(model.plateRequest, engine: doc.engine)
        #expect(plates.info.map(\.name) == ["Cyan", "Magenta", "Yellow", "Black"])
        #expect((plates.info.last?.coverage ?? 0) > 0)
        #expect(model.drawRequest?.plates == nil)
        plates.hidden = ["process:Black"]
        await plates.refresh(model.plateRequest, engine: doc.engine)
        #expect(model.drawRequest?.plates != nil)
        plates.overprint = true
        #expect(model.drawRequest?.plates == nil)
        await plates.refresh(model.plateRequest, engine: doc.engine)
        #expect(model.drawRequest?.plates != nil)
        #expect(try doc.engine.projectJson() == original)
        _ = try #require(model.addPage(.a4, landscape: true))
        #expect(model.drawRequest?.plates == nil)
        plates.hidden = []
        plates.overprint = false
        plates.visible = false
        await plates.refresh(model.plateRequest, engine: doc.engine)
        #expect(plates.info.isEmpty)
    }
}
