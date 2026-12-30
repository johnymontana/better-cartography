// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import CoreImage
import Testing

@MainActor @Suite(.serialized)
struct StudioPrintTests {
    @Test func proofBudgetAndRetryAreSharedByTheWholeScene() {
        let resolution = StudioProofResolution()
        let plate = resolution
        #expect(!resolution.recover(from: "Missing image"))
        #expect(plate.scale(2) == 2)
        #expect(resolution.recover(from: "GPU: terrain memory budget exceeded"))
        #expect(plate.scale(2) == 1)
        #expect(!plate.recover(from: "terrain canvas submission allowance exhausted"))
        plate.retry()
        #expect(resolution.scale(2) == 2)
        #expect(plate.recover(from: "terrain canvas submission allowance exhausted"))
        #expect(resolution.scale(1) == 0.5)
    }

    @Test func sheetAndViewerStayIndependent() async throws {
        let doc = MapDocument()
        let engine = doc.engine
        defer {
            UserDefaults.standard.removeObject(forKey: "LayoutProof.v1." + engine.documentId())
            doc.close()
        }
        let model = LayoutWorkspaceModel(document: doc)
        let page = try #require(model.addPage(.a4, landscape: true))
        try #require(model.addRectangle())
        let revision = engine.revision()
        let saved = try engine.projectJson()
        let session = StudioProofSession(origin: .drawing, pageID: page.id, frame: nil,
                                          layoutAvailable: true, mapSize: .zero)
        session.printReview = true
        session.plates.visible = true
        let proof = doc.proof
        proof.change(\.enabled, to: true)
        let choice = try #require(proof.profiles.first(where: { $0.id == proof.settings.profile }))
        proof.change(\.intent, to: "perceptual")
        proof.change(\.black, to: false)
        let cube = try engine.pageProofCube(profile: choice.bytes, intent: "perceptual", paper: false, black: false)
        #expect(proof.cube == cube)
        func request() -> LayoutPageDrawRequest {
            model.proofRequest(page: page, camera: session.pageCamera, plates: session.plates)
        }
        let cancelled = try TerrainOperationControl.forPrintPreview()
        cancelled.cancel()
        #expect(throws: (any Error).self) {
            try engine.capturePrintPage(pageId: page.id, revision: revision, control: cancelled)
        }
        let pageProof = try engine.capturePrintPage(pageId: page.id, revision: revision, control: TerrainOperationControl())
        #expect(throws: (any Error).self) { try engine.capturePrintPage(pageId: page.id, revision: revision + 1, control: TerrainOperationControl()) }
        let snapshot = StudioPrintScene(owner: engine.documentLifecycleControl().incarnationId(),
                                        revision: revision, scene: request().sceneKey)
        let inspect = try #require(StudioPlateRegion(request: request(), key: snapshot,
            view: CGSize(width: 400, height: 300), backing: 2, hidden: ["process:Cyan"], overprint: true))
        #expect(inspect.area.width <= 800 && inspect.area.height <= 600)
        let control = try TerrainOperationControl()
        _ = try pageProof.plateRegion(area: inspect.area, overprint: true, hidden: inspect.hidden, control: control)
        control.cancel()
        #expect(throws: (any Error).self) {
            try pageProof.plateRegion(area: inspect.area, overprint: true, hidden: [], control: control)
        }
        let plates = session.plates
        await plates.refresh(plates.request(request()), engine: engine)
        let inks = try engine.pageSeparations(pageId: page.id, overprint: false, control: TerrainOperationControl.forPrintPreview()).plates()
        #expect(plates.info == inks)
        #expect(try pageProof.separations(overprint: false).plates() == inks)
        let black = try #require(inks.first { $0.name == "Black" })
        plates.isolate(black.id)
        #expect(plates.hidden == Set(inks.map(\.id)).subtracting([black.id]))
        plates.overprint = true
        await plates.refresh(plates.request(request()), engine: engine)
        var preview = request()
        preview.vision = .deutan
        #expect(preview.plates != nil && preview.proof == cube)
        let other = preview.documentColors
        #expect(other.plates == nil && other.proof == nil && other.vision == .normal)
        #expect(other.sceneKey == preview.sceneKey && other.pasteboard == preview.pasteboard)
        #expect(!doc.proof.plates.enabled)
        proof.change(\.profile, to: "unavailable")
        #expect(request().proof == nil && proof.problem != nil)
        proof.change(\.profile, to: choice.id)
        #expect(request().proof == cube && proof.problem == nil)
        proof.change(\.enabled, to: false)
        session.vision = .gray
        session.endPrintReview()
        #expect(!session.plates.enabled && session.vision == .normal)
        #expect(request().proof == nil && request().plates == nil)
        #expect(try engine.projectJson() == saved)
        #expect(engine.revision() == revision)
    }

    @Test func checkReferenceRedPatchInEncodedSpace() throws {
        let sRGB = try #require(CGColorSpace(name: CGColorSpace.sRGB))
        let context = CIContext(options: [.workingColorSpace: sRGB])
        let bounds = CGRect(x: 0, y: 0, width: 1, height: 1)
        let red = CIImage(color: CIColor(red: 1, green: 0, blue: 0)).cropped(to: bounds)
        func pixel(_ check: StudioVision) -> [UInt8] {
            var bytes = [UInt8](repeating: 0, count: 4)
            context.render(check.apply(to: red), toBitmap: &bytes, rowBytes: 4, bounds: bounds,
                           format: .RGBA8, colorSpace: sRGB)
            return bytes
        }
        #expect(pixel(.normal) == [255, 0, 0, 255])
        let values: [(StudioVision, [Int])] = [
            (.gray, [127,127,127]), (.protan, [109,95,0]), (.deutan, [163,144,0]),
            (.tritan, [255,0,15]), (.contrast, [217,38,38])
        ]
        for (check, target) in values {
            let result = pixel(check)
            for i in 0..<3 { #expect(abs(Int(result[i]) - target[i]) <= 2, "\(check) · \(result)") }
            #expect(result[3] == 255)
        }
    }
}
