// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioProofDetailTests {
    @Test func oneRegisteredCropWithBoundedPhysicalPixels() throws {
        let page = LayoutPageSummary(id: "sheet", index: 0, name: "Sheet", sizePt: [600, 840],
                                     marginsPt: [0, 0, 0, 0], bleedPt: 0, guides: [], itemCount: 0)
        func crop(_ backing: Double, _ zoom: Double = 2, _ length: Double = 300,
                  center: CGPoint = CGPoint(x: 225, y: 125), proof: String = "Composite RGB") -> StudioDetailCrop? {
            StudioDetailCrop(owner: "live", revision: 31, operation: "pair", page: page, backing: backing, zoom: zoom,
                             center: center, viewport: CGSize(width: length, height: length), presentation: proof)
        }
        let standard = try #require(crop(1))
        let retina = try #require(crop(2))
        #expect(retina.size == standard.size)
        #expect(retina.x == 2 * standard.x && retina.y == 2 * standard.y)
        #expect(retina.midpoint == standard.midpoint)
        #expect(retina.width == 600 && retina.height == 600)
        #expect(retina != crop(2, proof: "Different"))
        #expect(retina != crop(2, center: CGPoint(x: 240, y: 124)))
        #expect(crop(1, 4) != crop(2, 2))
        #expect(crop(.infinity) == nil && crop(0) == nil && crop(2, .nan) == nil)
        let huge = try #require(crop(2, 8, 4_000))
        #expect(huge.width == 2048 && huge.size.width == 1024)
        let edge = try #require(crop(2, 4, 340, center: CGPoint(x: 1000, y: 2000)))
        #expect(edge.x + edge.width == 4800 && edge.y + edge.height == 6720)
        let a = standard.request("A"), b = standard.request("B")
        #expect(a.x == b.x && a.y == b.y && a.width == b.width && a.height == b.height && a.scale == b.scale)
        #expect(a.revision == b.revision && a.page == b.page && a.operation == b.operation)
    }

    @Test func retireOldCameraDocumentAndRevision() async throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document), engine = document.engine
        let page = try #require(model.addPage(.a4, landscape: false))
        var id: String?
        let added = document.performEngineEdit("Heading") { e in
            id = try JSONValue.parse(e.artAddText(pageId: page.id,
                specJson: #"{"at_pt":[24,74],"name":"Heading","content":"Harbor","font":{"family":"Helvetica","size_pt":24}}"#))["node"]?["id"]?.stringValue
            return id != nil
        }
        try #require(added)
        model.selectItems([try #require(id)])
        let target = try #require(ProofTitleTarget(model: model, pageID: page.id))
        let proposal = model.titlePreview
        await proposal.compareTitle(target, pair: ProofTitlePair())
        let record = try #require(proposal.record)
        let bounds = try engine.proofSheet(incarnation: target.owner, revision: target.revision,
                                          operation: record.operationID, page: page.id)
        let cache = StudioDetailCache()
        func crop(_ x: CGFloat, page sheet: LayoutPageSummary, owner: String) throws -> StudioDetailCrop {
            try #require(StudioDetailCrop(owner: owner, revision: target.revision, operation: record.operationID,
                page: sheet, backing: 2, zoom: 2, center: CGPoint(x: x, y: 65),
                viewport: CGSize(width: 320, height: 200), presentation: "Composite RGB", sheet: bounds))
        }
        let left = try crop(68, page: page, owner: target.owner)
        let right = try crop(360, page: page, owner: target.owner)
        let session = StudioProofSession(origin: .drawing, pageID: page.id, frame: nil,
                                         layoutAvailable: true, mapSize: .zero)
        session.comparing = true
        session.detail = true
        #expect(!session.candidateVisible(record.operationID, "A"))
        let old = Task { await cache.read(right, variants: ["A", "B"], engine: engine) }
        await Task.yield()
        old.cancel()
        await cache.read(left, variants: ["A", "B"], engine: engine)
        await old.value
        let b = try #require(cache.images["B"])
        #expect(cache.crop == left && b.width == 640 && b.height == 400)
        await cache.read(left, variants: ["Original"], engine: engine)
        #expect(cache.images.count == 3 && cache.images["B"] === b)
        // A new request and a disappearing view must also retire an
        // uncancelled caller, even when the native read hasn't started.
        let pending = Task { await cache.read(right, variants: ["A"], engine: engine) }
        let deadline = ContinuousClock.now + .seconds(2)
        while cache.crop != right && ContinuousClock.now < deadline { await Task.yield() }
        try #require(cache.crop == right)
        cache.retire()
        await pending.value
        #expect(cache.crop == nil && cache.images.isEmpty && cache.problem == nil)
        await cache.read(left, variants: ["A", "unknown"], engine: engine)
        #expect(cache.images.isEmpty && cache.problem != nil)
        await cache.read(left, variants: ["B"], engine: engine)
        #expect(cache.crop == left && cache.images.count == 1 && cache.problem == nil)
        session.displayedDetail = StudioDisplayedDetail(crop: left, variant: "B")
        #expect(session.candidateVisible(record.operationID, "B"))
        #expect(!session.candidateVisible(record.operationID, "A"))
        session.beginDetailDrag()
        #expect(session.cancelPan() && session.detailCancelled && session.comparing)
        #expect(!session.candidateVisible(record.operationID, "B"))
        session.endDetailDrag()
        #expect(session.candidateVisible(record.operationID, "B"))
        #expect(engine.revision() == target.revision && proposal.canApply)
        // Deliberately let an obsolete native read finish after the new
        // camera has published. It must receive Stop and lose publication.
        var release: CheckedContinuation<Void, Never>?
        var obsolete: TerrainOperationControl?
        let delayed = StudioDetailCache { _, request, control in
            if request.x == right.x {
                obsolete = control
                await withCheckedContinuation { release = $0 }
            }
            return b
        }
        let superseded = Task { await delayed.read(right, variants: ["A"], engine: engine) }
        let timeout = ContinuousClock.now + .seconds(5)
        while release == nil && ContinuousClock.now < timeout { await Task.yield() }
        defer { release?.resume() }
        try #require(release != nil)
        await delayed.read(left, variants: ["B"], engine: engine)
        #expect(obsolete?.isCancelled() == true)
        release?.resume()
        release = nil
        await superseded.value
        #expect(delayed.crop == left && delayed.images["B"] === b && delayed.images["A"] == nil)
        let wrong = try crop(68, page: page, owner: "retired")
        await cache.read(wrong, variants: ["B"], engine: engine)
        #expect(cache.images.isEmpty && cache.problem != nil)
        let other = try #require(model.addPage(.a4, landscape: true))
        let visit = session.detailVisit
        session.choose(other.id)
        #expect(session.detailVisit != visit)
        #expect(!session.candidateVisible(record.operationID, "B") && session.displayedDetail == nil)
        let invalid = try crop(68, page: other, owner: target.owner)
        await cache.read(invalid, variants: ["B"], engine: engine)
        #expect(cache.images.isEmpty && cache.problem != nil)
        await cache.read(left, variants: ["B"], engine: engine)
        #expect(cache.images.isEmpty && cache.problem != nil)
        await proposal.discard()
    }
}
