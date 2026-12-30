// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers

/// Placed images in the Layout workspace (#874): File ▸ Place… and a drop
/// put a PNG on the page as one undo step (the asset itself marks the
/// document edited), crop mode's handles send one crop when the button
/// comes up and nothing on Escape, the inspector reads the engine's
/// effective resolution, ⇧⌘P is Place… only in the Layout workspace, and a
/// saved package keeps the asset.
@MainActor @Suite(.serialized)
struct LayoutImageTests {
    private let type = "com.bettercartography.bcarto.project"

    private struct Fixture {
        let directory: URL
        let document: MapDocument
        let model: LayoutWorkspaceModel
        let manager: UndoManager
        let page: LayoutPageSummary
        let geometry: LayoutPageGeometry
    }

    /// A `width` × `height` PNG, red on its left half and green on its
    /// right, written into `directory` (owner decision D-3: generated, never
    /// committed).
    private func png(_ name: String, in directory: URL, width: Int = 40, height: Int = 20) throws -> URL {
        let space = try #require(CGColorSpace(name: CGColorSpace.sRGB))
        let context = try #require(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                                             bytesPerRow: 0, space: space,
                                             bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        context.setFillColor(CGColor(srgbRed: 1, green: 0, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width / 2, height: height))
        context.setFillColor(CGColor(srgbRed: 0, green: 0.8, blue: 0, alpha: 1))
        context.fill(CGRect(x: width / 2, y: 0, width: width - width / 2, height: height))
        let image = try #require(context.makeImage())
        let url = directory.appendingPathComponent(name)
        let destination = try #require(CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        #expect(CGImageDestinationFinalize(destination))
        return url
    }

    /// An A4 page at 100 % in a 900 × 1000 pt canvas; each edit its own
    /// undo group, as each event is in the app.
    private func fixture(_ name: String) throws -> Fixture {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("874-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let document = MapDocument()
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let defaults = try #require(UserDefaults(suiteName: "874-\(name)-\(UUID().uuidString)"))
        let model = LayoutWorkspaceModel(document: document, defaults: defaults)
        model.canvasSize = CGSize(width: 900, height: 1000)
        manager.beginUndoGrouping()
        let page = try #require(model.addPage(.a4, landscape: false))
        manager.endUndoGrouping()
        model.pasteboard = LayoutPasteboard(zoom: 1)
        let geometry = try #require(model.pageGeometry)
        return Fixture(directory: directory, document: document, model: model, manager: manager, page: page,
                       geometry: geometry)
    }

    private func close(_ f: Fixture) {
        f.document.close()
        try? FileManager.default.removeItem(at: f.directory)
    }

    private func step<T>(_ f: Fixture, _ body: () throws -> T) rethrows -> T {
        f.manager.beginUndoGrouping()
        defer { f.manager.endUndoGrouping() }
        return try body()
    }

    @Test func linkedFileChangesRefreshThePreflightInspectorAtTheSameRevision() async throws {
        let f = try fixture("linkedPreflight")
        defer { close(f) }
        let url = try png("Lookout.png", in: f.directory)
        let data = try Data(contentsOf: url)
        let store = LinkedImageGrantStore(directory: f.directory.appendingPathComponent("Grants"))
        let doc = f.document
        let grant = try LinkedImageGrant(url: url, portability: "permitted", documentID: doc.engine.documentId())
        let token = try store.register(grant)
        let added = step(f) {
            doc.performScopedEngineEdit("Place linked image") { engine, admission in
                _ = try engine.artAddLinkedImage(admission: admission, documentId: engine.documentId(),
                    expectedRevision: engine.revision(), pageId: f.page.id, specJson: #"{"path":"","at_pt":[30,30]}"#,
                    bookmark: token, sourceName: "Lookout.png", bytes: data, portability: "permitted")
                return true
            }
        }
        #expect(added)
        doc.linkedImages = LinkedImageCoordinator(document: doc, store: store)
        try await doc.linkedImages.refresh(force: true)
        let inventory = try #require(doc.linkedImages.inventory)
        let link = try #require(inventory.links.first)
        #expect(link.hasReadableCopyPermission)
        #expect(link.placements(on: [f.page]).first?.contains(f.page.name) == true)
        #expect(!link.placements(on: [f.page]).joined().contains(token))
        let review = doc.printReview
        review.request.profile = "proof"
        let before = review.key(doc)
        await review.refresh(doc, for: before)
        let initial = try #require(review.result)
        #expect(!initial.report.findings.contains { $0.code == "ASSET-01" })
        let export = PageExportRunner(engine: doc.engine, documentName: "Lookout", directory: f.directory,
                                      preflight: { try doc.flushPendingDocumentEdits() })
        export.review.document = doc
        export.review.selected = "Multipage PDF"
        let reviewed = export.review.current(export.choices)
        await export.review.read(reviewed)
        let report = try #require(export.review.report)
        for (index, finding) in report.preflight.findings.enumerated() where finding.severity == "warning" {
            export.review.accept(index, at: reviewed)
        }
        let admission = try #require(export.destinationAdmission)
        let pdf = f.directory.appendingPathComponent("out.pdf")
        try FileManager.default.moveItem(at: url, to: f.directory.appendingPathComponent("Moved.png"))
        #expect(export.readyForReviewedExport)
        await export.destinationChosen(pdf, admission: admission)
        #expect(!export.readyForReviewedExport)
        #expect(!export.isRunning)
        #expect(!FileManager.default.fileExists(atPath: pdf.path))
        #expect(!FileManager.default.fileExists(atPath: pdf.path + ".manifest.json"))
        let refreshed = export.review.current(export.choices)
        #expect(reviewed.documentRevision == refreshed.documentRevision)
        #expect(reviewed.pageGeneration != refreshed.pageGeneration)
        await export.review.read(refreshed)
        #expect(export.review.report?.preflight.findings.contains { $0.code == "ASSET-01" } == true)

        let changed = review.key(doc)
        #expect(before.revision == changed.revision && before.pageGeneration != changed.pageGeneration)
        await review.refresh(doc, for: changed)
        let finding = try #require(review.result?.report.findings.first { $0.code == "ASSET-01" })
        #expect(finding.evidence["reason"]?.stringValue == "missing")
        #expect(finding.remedies.first?.operationID == "asset.link.list")
        f.model.locatePreflight(finding.target)
        #expect(doc.state.selectedArtIDs.first == finding.target.artID)
        let id = try #require(finding.target.artID)
        #expect(step(f) { f.model.setCrop(id, [1, 1, 35, 16]) })
        let cropped = try #require(f.model.imageRecord(id))
        let missing = try await doc.linkedImages.refresh(force: true)
        let old = try #require(missing.links.first)
        #expect(!old.hasReadableCopyPermission)
        let moved = f.directory.appendingPathComponent("Moved.png")
        let replacement = try LinkedImageGrant(url: moved, portability: "permitted", documentID: missing.documentId)
        let next = try store.register(replacement)
        let linked = step(f) {
            doc.performScopedEngineEdit("Relink Image") { engine, admission in
                _ = try engine.assetLinkRelink(admission: admission, documentId: missing.documentId,
                    instance: missing.instance, expectedRevision: missing.revision, oldBookmark: old.bookmark,
                    bookmark: next, sourceName: moved.lastPathComponent, bytes: data, portability: "permitted")
                return true
            }
        }
        #expect(linked)
        let updated = try await doc.linkedImages.refresh(force: true)
        #expect(updated.links.first?.hasReadableCopyPermission == true)
        let fixed = try #require(f.model.imageRecord(id))
        #expect(fixed.transform == cropped.transform && fixed.cropPx == cropped.cropPx)
        let portable = f.directory.appendingPathComponent("Portable.bcarto")
        _ = try doc.engine.saveAsPortable(documentId: updated.documentId, instance: updated.instance,
            expectedRevision: updated.revision, destination: portable.path)
        let copy = MapDocument()
        defer { copy.close() }
        try copy.read(from: portable, ofType: "com.bettercartography.bcarto.project")
        #expect(try LinkedImageInventory.read(copy.engine).links.isEmpty)
        #expect(try LinkedImageInventory.read(doc.engine).links.first?.bookmark == next)
        f.manager.undo()
        doc.consumeNativeHistory()
        let restored = try #require(f.model.imageRecord(id))
        #expect(restored.linkedBookmark == old.bookmark)
        #expect(restored.transform == cropped.transform && restored.cropPx == cropped.cropPx)
    }

    // MARK: Pure

    @Test func cropHandlesMoveTheirEdgesToWholePixelsInsideTheSource() {
        let crop: [Double] = [10, 10, 20, 10]
        let px: [Double] = [40, 20]
        #expect(LayoutCrop.moved(crop, handle: .right, dxPx: -5.4, dyPx: 3, px: px) == [10, 10, 15, 10])
        #expect(LayoutCrop.moved(crop, handle: .topLeft, dxPx: -50, dyPx: -50, px: px) == [0, 0, 30, 20])
        #expect(LayoutCrop.moved(crop, handle: .bottomRight, dxPx: 50, dyPx: 50, px: px) == [10, 10, 30, 10])
        // Never less than a pixel a side.
        #expect(LayoutCrop.moved(crop, handle: .left, dxPx: 100, dyPx: 0, px: px) == [29, 10, 1, 10])
        #expect(LayoutCrop.moved(crop, handle: .bottom, dxPx: 0, dyPx: -100, px: px) == [10, 10, 20, 1])
        #expect(LayoutImageRecord.formatPixels(945) == "945" && LayoutImageRecord.formatPixels(1.5) == "1.50")
        #expect(LayoutWorkspaceModel.isPlaceableImage(URL(fileURLWithPath: "/a/B.TIF")))
        #expect(!LayoutWorkspaceModel.isPlaceableImage(URL(fileURLWithPath: "/a/b.svg")))
        #expect(LayoutArtKind(rawValue: "image") == .image && LayoutArtKind.image.symbol == "photo")
    }

    @Test func boxPatchesKeepTheTransformsLinearPart() throws {
        let json = #"""
        {"page_id":"p","page_index":0,"index":0,"bounds_pt":[0,0,1,1],
         "node":{"id":"a","name":"Photo","visible":true,"locked":false,"transform":[2,0,0,2,10,20],
          "kind":{"type":"image","asset":"q.png","sha256":"ab","px":[945,630],"crop_px":[0,0,945,630],
                  "w":113.4,"h":75.5,"source_name":"q.png"}},
         "image":{"asset":"q.png","asset_present":true,"sha256":"ab","px":[945,630],"crop_px":[0,0,945,630],
                  "size_pt":[226.8,151.2],"effective_ppi":[300.0,299.6],"profile":null,"source_name":"q.png",
                  "page_transform":[2,0,0,2,10,20]}}
        """#
        let image = try #require(LayoutImageRecord.decode(json))
        #expect(image.ppiText == "300 ppi" && image.pixelsText == "945 × 630 px" && !image.isLowResolution)
        let fitted = try #require(LayoutImageBoxPatch.fitTransform(image, on: [300, 300]))
        #expect(fitted == [300 / image.width, 0, 0, 200 / image.height, 0, 50])
        #expect(LayoutImageBoxPatch.fitTransform(image, on: [300, 0]) == nil)
        #expect(LayoutImageBoxPatch.x(5, of: image).jsonText == #"{"transform":[2,0,0,2,5,20]}"#)
        // 189 pt wide on the page is 94.5 in the node's space at × 2, and
        // the crop's 3 : 2 aspect makes it 126 × 84 pt on the page.
        let size = try #require(LayoutImageBoxPatch.width(189, of: image).size)
        #expect(abs(size[0] - 94.5) < 1e-9 && abs(size[1] - 63) < 1e-9)
        let tall = try #require(LayoutImageBoxPatch.height(126, of: image).size)
        #expect(abs(tall[0] - 94.5) < 1e-9 && abs(tall[1] - 63) < 1e-9)
        let crop = try #require(LayoutCrop(image))
        // Pixel (0, 0) at the box's corner; 113.4 × 2 / 945 points a pixel.
        #expect(crop.origin == CGPoint(x: 10, y: 20) && abs(crop.scaleX - 0.24) < 1e-12)
    }

    /// In a group scaled by 3 and moved by (30, 40), the image's own
    /// transform is [1, 0, 0, 1, 10, 20] and its page transform
    /// [3, 0, 0, 3, 60, 100]: X and Y are on the page, and a page move of
    /// 30 pt is 10 in the group's space.
    @Test func boxPatchesOfAnImageInAGroupGoThroughTheGroup() throws {
        let json = #"""
        {"page_id":"p","page_index":0,"index":0,"bounds_pt":[60,100,180,160],"parent_id":"g",
         "node":{"id":"a","name":"Photo","visible":true,"locked":false,"transform":[1,0,0,1,10,20],
          "kind":{"type":"image","asset":"q.png","sha256":"ab","px":[40,20],"crop_px":[0,0,40,20],
                  "w":40,"h":20,"source_name":"q.png"}},
         "image":{"asset":"q.png","asset_present":true,"sha256":"ab","px":[40,20],"crop_px":[0,0,40,20],
                  "size_pt":[120,60],"effective_ppi":[24,24],"profile":null,"source_name":"q.png",
                  "page_transform":[3,0,0,3,60,100]}}
        """#
        let image = try #require(LayoutImageRecord.decode(json))
        #expect(image.x == 60 && image.y == 100)
        #expect(LayoutImageBoxPatch.x(90, of: image).transform == [1, 0, 0, 1, 20, 20])
        #expect(LayoutImageBoxPatch.y(70, of: image).transform == [1, 0, 0, 1, 10, 10])
        #expect(LayoutImageBoxPatch.width(60, of: image).size == [20, 10])
        let crop = try #require(LayoutCrop(image))
        #expect(crop.origin == CGPoint(x: 60, y: 100) && crop.scaleX == 3 && crop.scaleY == 3)
        #expect(crop.sourceRect == CGRect(x: 60, y: 100, width: 120, height: 60))
    }

    // MARK: Through the engine

    @Test func aPlacedImageSymbolPastesIntoAnotherDocumentAndDetachesAtOriginalSize() async throws {
        let source = try fixture("clipboard-source")
        let target = try fixture("clipboard-target")
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally(); close(source); close(target) }
        let file = try png("Cabin.png", in: source.directory)
        let id = try #require(step(source) { source.model.placeImages([file], at: CGPoint(x: 40, y: 60)) }.first)
        let original = try #require(source.model.imageRecord(id))
        let empty = try #require(source.model.artworkLibrary())
        let make: [String: Any] = ["type": "new_symbol", "name": "Cabin", "art_ids": [id]]
        step(source) { #expect(source.model.applyLibraryEdit(make, "New Symbol", snapshot: empty)) }
        let first = try #require(source.model.selection.items.first)
        let task = try #require(source.model.copyArtwork(cut: false, to: board))
        let copied = await task.value
        #expect(copied)
        try FileManager.default.removeItem(at: file)
        step(target) { #expect(target.model.pasteArtwork(inPlace: true, from: board)) }
        let placed = try #require(target.model.selection.items.first)
        #expect(placed.kind == .symbolInstance)
        #expect(placed.id != first.id)
        #expect(placed.boundsPt == first.boundsPt)
        #expect(target.model.artworkLibrary()?.symbols.count == 1)
        target.manager.undo()
        target.document.consumeNativeHistory()
        #expect(target.model.pageItems.isEmpty)
        #expect(target.model.artworkLibrary()?.symbols.isEmpty == true)
        target.manager.redo()
        target.document.consumeNativeHistory()
        let library = try #require(target.model.artworkLibrary())
        let detach = ["type": "detach", "art_id": placed.id]
        step(target) { #expect(target.model.applyLibraryEdit(detach, "Detach Artwork", snapshot: library)) }
        let item = try #require(target.model.pageItems.first { $0.parentID == placed.id })
        let image = try #require(target.model.imageRecord(item.id))
        #expect(image.assetPresent && image.sha256 == original.sha256)
        #expect(image.px == original.px && image.cropPx == original.cropPx)
    }

    @Test func fitIsScopedToTheDisplayedCropAndHistory() throws {
        let f = try fixture("fit")
        defer { close(f) }
        let file = try png("Estuary.png", in: f.directory)
        let ids = step(f) { f.model.placeImages([file], at: CGPoint(x: 40, y: 20)) }
        let id = try #require(ids.first)
        #expect(step(f) { f.model.setCrop(id, [4, 2, 26, 9]) })
        let cropped = try #require(f.model.imageRecord(id))
        let origin = try #require(f.model.gestureOrigin())
        f.model.setSelection([])
        #expect(!f.model.fitImage(cropped, origin: origin))
        f.model.setSelection([id])
        #expect(step(f) { f.model.fitImage(cropped, origin: origin) })
        let fit = try #require(f.model.imageRecord(id))
        #expect(fit.cropPx == cropped.cropPx)
        #expect(abs(fit.sizePt[0] - f.page.width) < 0.0001)
        #expect(abs(fit.y * 2 + fit.sizePt[1] - f.page.height) < 0.0001)
        #expect(!f.model.fitImage(cropped, origin: origin))
        f.manager.undo()
        f.document.consumeNativeHistory()
        #expect(f.model.imageRecord(id) == cropped)
        let before = try #require(f.model.gestureOrigin())
        let snapshot = try f.document.engine.projectJson()
        try f.document.engine.loadProjectJson(json: snapshot)
        let reopened = try f.document.engine.projectJson()
        #expect(!f.model.fitImage(cropped, origin: before))
        #expect(try f.document.engine.projectJson() == reopened)
    }

    @Test func placingIsOneUndoStepAndTheSameBytesShareOneAsset() throws {
        let f = try fixture("place")
        defer { close(f) }
        let file = try png("photo.png", in: f.directory)
        let revision = f.document.engine.revision()
        let placed = step(f) { f.model.placeImages([file]) }
        let id = try #require(placed.first)
        #expect(f.document.engine.revision() == revision + 1, "one engine edit")
        #expect(f.manager.undoActionName == "Place Image")
        #expect(f.document.state.selectedArtIDs == [id])
        #expect(f.model.selectedImageItem?.id == id && f.model.pageItems.last?.kind == .image)
        let image = try #require(f.model.imageRecord(id))
        #expect(image.asset == "photo.png" && image.assetPresent && image.sha256.count == 64)
        #expect(image.px == [40, 20] && image.cropPx == [0, 0, 40, 20])
        #expect(f.document.engine.listAssets().map(\.name) == ["photo.png"])
        #expect(f.document.isDocumentEdited)
        // The same bytes from another name reuse the asset.
        let copy = f.directory.appendingPathComponent("copy.png")
        try FileManager.default.copyItem(at: file, to: copy)
        let again = step(f) { f.model.placeImages([copy], at: CGPoint(x: 100, y: 200)) }
        let second = try #require(again.first)
        #expect(f.model.imageRecord(second)?.asset == "photo.png")
        #expect(f.model.imageRecord(second)?.x == 100 && f.model.imageRecord(second)?.y == 200)
        #expect(f.document.engine.listAssets().count == 1)
        // Undo removes the second image only.
        f.manager.undo(); f.document.consumeNativeHistory()
        #expect(f.model.pageItems.map(\.id) == [id])
        // A file that is not an image is refused with the engine's words
        // and adds nothing.
        let text = f.directory.appendingPathComponent("notes.png")
        try Data("not an image".utf8).write(to: text)
        let before = f.document.engine.revision()
        #expect(step(f) { f.model.placeImages([text]) }.isEmpty)
        #expect(f.model.errorMessage?.contains("PNG, JPEG or TIFF") == true)
        #expect(f.document.engine.revision() == before)
        #expect(f.document.engine.listAssets().count == 1)
    }

    @Test func aDropPlacesTheImagesAtThePointer() throws {
        let f = try fixture("drop")
        defer { close(f) }
        let file = try png("drop.png", in: f.directory)
        let svg = f.directory.appendingPathComponent("pin.svg")
        try Data("<svg/>".utf8).write(to: svg)
        #expect(!f.model.dropImages([svg], atView: f.geometry.viewPoint(CGPoint(x: 50, y: 60))))
        #expect(step(f) { f.model.dropImages([file, svg], atView: f.geometry.viewPoint(CGPoint(x: 50, y: 60))) })
        let id = try #require(f.model.pageItems.first?.id)
        let image = try #require(f.model.imageRecord(id))
        #expect(abs(image.x - 50) < 1e-9 && abs(image.y - 60) < 1e-9)
    }

    @Test func aCropIsOneStepOnMouseUpAndEscapeSendsNothing() throws {
        let f = try fixture("crop")
        defer { close(f) }
        let file = try png("photo.png", in: f.directory)
        let id = try #require(step(f) { f.model.placeImages([file], at: CGPoint(x: 100, y: 100)) }.first)
        // 40 × 20 px at 72 ppi: 40 × 20 pt at (100, 100).
        let placed = try #require(f.model.imageRecord(id))
        #expect(placed.sizePt == [40, 20])

        // Double-click enters crop mode.
        #expect(f.model.enterCrop(atView: f.geometry.viewPoint(CGPoint(x: 120, y: 110))))
        #expect(f.model.crop?.artID == id)
        let drawing = f.model.overlayDrawing(f.geometry)
        #expect(drawing.source == f.geometry.viewRect(CGRect(x: 100, y: 100, width: 40, height: 20)))
        let revision = f.document.engine.revision()
        let undoName = f.manager.undoActionName

        // Drag the left handle 20 pt right: nothing reaches the engine
        // until the button comes up.
        f.model.pointerDown(at: f.geometry.viewPoint(CGPoint(x: 100, y: 110)), extend: false)
        #expect(f.model.crop?.gesture?.handle == .left)
        for x in stride(from: 102.0, through: 120, by: 2) {
            f.model.pointerDragged(to: f.geometry.viewPoint(CGPoint(x: x, y: 110)), constrained: false)
            #expect(f.document.engine.revision() == revision)
        }
        #expect(f.model.crop?.draft == [20, 0, 20, 20])

        // Escape mid-drag: the draft goes, nothing is sent, crop mode stays.
        #expect(f.model.escape())
        #expect(f.model.crop?.gesture == nil && f.model.crop?.draft == [0, 0, 40, 20])
        #expect(f.model.pointerUp())
        #expect(f.document.engine.revision() == revision && f.manager.undoActionName == undoName)
        #expect(f.model.imageRecord(id)?.cropPx == [0, 0, 40, 20])

        // The same drag released: one crop, the kept half where it was.
        f.model.pointerDown(at: f.geometry.viewPoint(CGPoint(x: 100, y: 110)), extend: false)
        f.model.pointerDragged(to: f.geometry.viewPoint(CGPoint(x: 120, y: 110)), constrained: false)
        step(f) { #expect(f.model.pointerUp()) }
        #expect(f.document.engine.revision() == revision + 1, "one engine edit")
        #expect(f.manager.undoActionName == "Crop Image")
        let cropped = try #require(f.model.imageRecord(id))
        #expect(cropped.cropPx == [20, 0, 20, 20])
        #expect(cropped.x == 120 && cropped.sizePt == [20, 20])
        #expect(f.model.crop?.cropPx == [20, 0, 20, 20], "crop mode follows the new crop")

        // Escape when idle leaves crop mode; again, it deselects.
        #expect(f.model.escape())
        #expect(f.model.crop == nil && f.document.state.selectedArtIDs == [id])
        #expect(f.document.engine.revision() == revision + 1)

        // One undo restores the whole image in its place.
        f.manager.undo(); f.document.consumeNativeHistory()
        let back = try #require(f.model.imageRecord(id))
        #expect(back.cropPx == [0, 0, 40, 20] && back.x == 100)

        // The inspector's fields and Reset Crop are one step each.
        step(f) { #expect(f.model.commitCropField(id, index: 2, text: "10")) }
        #expect(f.model.imageRecord(id)?.cropPx == [0, 0, 10, 20] && f.manager.undoActionName == "Crop Image")
        #expect(!f.model.commitCropField(id, index: 2, text: "wide"))
        #expect(!f.model.commitCropField(id, index: 2, text: "100"), "outside the pixels")
        #expect(f.model.errorMessage != nil)
        step(f) { #expect(f.model.resetCrop(id)) }
        #expect(f.model.imageRecord(id)?.cropPx == [0, 0, 40, 20] && f.manager.undoActionName == "Reset Crop")
    }

    /// An image in a moved and scaled group: the inspector reads its size
    /// and resolution on the page, and crop handles sit on its pixels
    /// there, with a drag measured at the group's scale.
    @Test func anImageInAScaledGroupIsCroppedWhereThePageShowsIt() throws {
        let f = try fixture("group")
        defer { close(f) }
        let file = try png("photo.png", in: f.directory)
        let id = try #require(step(f) { f.model.placeImages([file], at: CGPoint(x: 100, y: 100)) }.first)
        var group = ""
        step(f) {
            #expect(f.document.performEngineEdit("Group") { engine in
                let record = try engine.artGroup(artIds: [id], name: nil)
                group = (try? JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8)))?.id ?? ""
                return true
            })
        }
        let scaled = #"{"transform":[2,0,0,2,10,20]}"#
        step(f) { #expect(f.document.performEngineEdit("Scale") { try $0.artSet(artId: group, patchJson: scaled) }) }
        // 40 × 20 px, 40 × 20 pt in the group, × 2 on the page at (210, 220).
        let image = try #require(f.model.imageRecord(id))
        #expect(image.x == 210 && image.y == 220 && image.sizePt == [80, 40])
        #expect(image.effectivePpi == [36, 36])
        f.model.selectItems([id])
        #expect(f.model.enterCrop(id))
        #expect(f.model.overlayDrawing(f.geometry).source
                == f.geometry.viewRect(CGRect(x: 210, y: 220, width: 80, height: 40)))
        // The left handle 40 pt right on the page: 20 source pixels.
        f.model.pointerDown(at: f.geometry.viewPoint(CGPoint(x: 210, y: 240)), extend: false)
        #expect(f.model.crop?.gesture?.handle == .left)
        f.model.pointerDragged(to: f.geometry.viewPoint(CGPoint(x: 250, y: 240)), constrained: false)
        #expect(f.model.crop?.draft == [20, 0, 20, 20])
        step(f) { #expect(f.model.pointerUp()) }
        let cropped = try #require(f.model.imageRecord(id))
        #expect(cropped.cropPx == [20, 0, 20, 20] && cropped.x == 250 && cropped.sizePt == [40, 40])
        // X and W are page values: the box goes to x 300, 100 pt wide.
        step(f) { #expect(f.model.setImageBox(id, .x(300, of: cropped), actionName: "Move Image")) }
        let moved = try #require(f.model.imageRecord(id))
        #expect(moved.x == 300 && moved.y == 220)
        step(f) { #expect(f.model.setImageBox(id, .width(100, of: moved), actionName: "Resize Image")) }
        let resized = try #require(f.model.imageRecord(id))
        #expect(resized.sizePt == [100, 100] && resized.effectivePpi == [14.4, 14.4])
    }

    @Test func aRotatedOrLockedImageHasNoCropHandles() throws {
        let f = try fixture("rotated")
        defer { close(f) }
        let file = try png("photo.png", in: f.directory)
        let id = try #require(step(f) { f.model.placeImages([file], at: CGPoint(x: 100, y: 100)) }.first)
        let rotate = #"{"art_ids":["\#(id)"],"op":{"type":"rotate","angle_deg":30}}"#
        step(f) { #expect(f.document.performEngineEdit("Rotate") { _ = try $0.artTransform(requestJson: rotate); return true }) }
        #expect(!f.model.enterCrop(id))
        #expect(f.model.crop == nil && f.model.errorMessage?.contains("not rotated") == true)
        #expect(f.model.imageRecord(id)?.isAxisAligned == false)
    }

    @Test func savingAndReopeningKeepsTheImageAndItsAsset() async throws {
        let f = try fixture("save")
        defer { close(f) }
        let file = try png("photo.png", in: f.directory)
        let id = try #require(step(f) { f.model.placeImages([file]) }.first)
        step(f) { #expect(f.model.setCrop(id, [20, 0, 20, 20])) }
        let package = f.directory.appendingPathComponent("image.bcarto")
        f.document.fileType = type
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            f.document.save(to: package, ofType: type, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        #expect(FileManager.default.fileExists(atPath: package.appendingPathComponent("assets/photo.png").path))
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.read(from: package, ofType: type)
        let back = LayoutWorkspaceModel(document: reopened,
                                        defaults: try #require(UserDefaults(suiteName: "874-reopen-\(UUID())")))
        reopened.changed()
        let image = try #require(back.imageRecord(id))
        #expect(image.assetPresent && image.cropPx == [20, 0, 20, 20])
        #expect(image.sha256 == f.model.imageRecord(id)?.sha256)
    }

    // MARK: The menu

    /// ⇧⌘P is File ▸ Place… in the Layout workspace and Map ▸ Projection…
    /// on the map: each is enabled only where it applies.
    @Test func shiftCommandPIsPlaceInTheLayoutAndProjectionOnTheMap() throws {
        _ = NSApplication.shared
        let menu = MainMenu.build()
        let items = menu.items.compactMap(\.submenu).flatMap(\.items)
        let place = try #require(items.first { $0.action == #selector(MapWindowController.placeImage(_:)) })
        let projection = try #require(items.first { $0.action == #selector(MapDocument.chooseProjection(_:)) })
        #expect(place.title == "Place…" && place.keyEquivalent == "P")
        #expect(projection.keyEquivalent == "P")
        #expect(place.menu?.title == "File")

        let document = MapDocument()
        defer { document.close() }
        let suite = try #require(UserDefaults(suiteName: "874-menu-\(UUID().uuidString)"))
        let controller = MapWindowController(document: document, preferences: suite)
        document.addWindowController(controller)
        // On the map: Projection…, not Place….
        #expect(!controller.validateMenuItem(place))
        #expect(document.validateMenuItem(projection))
        // In the layout without a page: neither has a target.
        controller.showLayout()
        #expect(controller.isLayoutVisible)
        #expect(!controller.validateMenuItem(place))
        #expect(!document.validateMenuItem(projection))
        // With a page: Place….
        let layout = try #require(controller.layoutWorkspace)
        _ = layout.model.addPage(.a4, landscape: false)
        #expect(controller.validateMenuItem(place))
        #expect(!document.validateMenuItem(projection))
        controller.showMap()
        #expect(!controller.validateMenuItem(place) && document.validateMenuItem(projection))
    }
}
