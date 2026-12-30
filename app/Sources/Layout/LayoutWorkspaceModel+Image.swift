// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreGraphics
import Foundation

/// Placed images on the Layout page (#874): File ▸ Place… and a drop put a
/// PNG, JPEG or TIFF on the selected page, the image inspector reads its
/// effective resolution, and crop mode crops it. Every value comes from the
/// engine: placing is `Engine.art_add_image` (`art.image.add`, which probes
/// the file, copies it into the package assets, reusing identical bytes, and
/// adds the node), the inspector reads `Engine.art_image_get`, and a crop is
/// `Engine.art_image_set` (`art.image.set`), which keeps the pixels' size and
/// place on the page. Each accepted edit is one undo step; adding the asset
/// is not (as File ▸ Import Symbol… is not), so it marks the document edited
/// on its own. Crop mode follows #849's rule: nothing reaches the engine
/// while a handle is dragged, mouse-up sends one crop, Escape sends none.
extension LayoutWorkspaceModel {
    // MARK: Placing

    /// Place each file on the selected page, one undo step ("Place Image")
    /// each, and select what was placed. With `at` (page points, a drop)
    /// the first image's top-left corner goes there and each next one 10 pt
    /// further down and right; without it the engine puts each on the
    /// margin box at the resolution it declares. Returns the new ids; a
    /// refused file is skipped, with `errorMessage` saying why.
    @discardableResult
    func placeImages(_ urls: [URL], at point: CGPoint? = nil) -> [String] {
        guard let page = selectedPage, !urls.isEmpty else { return [] }
        crop = nil
        let assetsBefore = document.engine.listAssets().count
        var placed: [String] = []
        var refusal: Error?
        for (n, url) in urls.enumerated() {
            var spec: [String: Any] = ["path": url.path]
            if let point {
                let offset = Double(n) * 10
                spec["at_pt"] = [Double(point.x) + offset, Double(point.y) + offset]
            }
            guard let data = try? JSONSerialization.data(withJSONObject: spec, options: [.sortedKeys]),
                  let json = String(data: data, encoding: .utf8) else { continue }
            var added: String?
            document.performEngineEdit("Place Image", onError: { refusal = $0 }) { engine in
                let record = try engine.artAddImage(pageId: page.id, specJson: json)
                added = (try? JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8)))?.id
                return true
            }
            if let added { placed.append(added) }
        }
        // The asset is not an undo step: undoing the placement leaves it in
        // the package, so the document has changed either way.
        if document.engine.listAssets().count != assetsBefore { document.markDocumentNonUndoableChange() }
        if let refusal { fail(refusal) } else if !placed.isEmpty { clearError() }
        if !placed.isEmpty { selectItems(placed) }
        return placed
    }

    /// Whether a URL is a file this build places, by its extension: PNG,
    /// JPEG or TIFF. The engine checks the bytes.
    static func isPlaceableImage(_ url: URL) -> Bool {
        url.isFileURL && ["png", "jpg", "jpeg", "tif", "tiff"].contains(url.pathExtension.lowercased())
    }

    /// A drop on the canvas at `viewPoint`: the placeable files go on the
    /// page there. `false` when nothing could be placed.
    @discardableResult
    func dropImages(_ urls: [URL], atView viewPoint: CGPoint) -> Bool {
        let files = urls.filter(Self.isPlaceableImage)
        guard !files.isEmpty, let geometry = pageGeometry else { return false }
        return !placeImages(files, at: geometry.pagePoint(viewPoint)).isEmpty
    }

    // MARK: The inspector

    /// The one selected item when it is a placed image; `nil` otherwise.
    var selectedImageItem: LayoutArtItem? {
        let items = selection.items
        guard items.count == 1, let item = items.first, item.kind == .image else { return nil }
        return item
    }

    /// `Engine.art_image_get` for `artID`, read again on each page change.
    func imageRecord(_ artID: String) -> LayoutImageRecord? {
        let key = "\(artID)#\(document.state.pageGeneration)"
        if let cached = cachedImage, cached.key == key { return cached.record }
        let record = (try? document.engine.artImageGet(artId: artID)).flatMap(LayoutImageRecord.decode)
        cachedImage = (key, record)
        return record
    }

    /// Crop the image to `cropPx` (`[x, y, w, h]` source pixels) as one undo
    /// step named `actionName`, keeping the pixels' size and place on the
    /// page. `true` when the engine accepted it, changed or not.
    @discardableResult
    func setCrop(_ artID: String, _ cropPx: [Double], actionName: String = "Crop Image") -> Bool {
        guard cropPx.count == 4,
              let data = try? JSONSerialization.data(withJSONObject: ["crop_px": cropPx], options: [.sortedKeys]),
              let json = String(data: data, encoding: .utf8) else { return false }
        return imageEdit(actionName) { try $0.artImageSet(artId: artID, patchJson: json) }
    }

    /// A Crop field (X, Y, W or H in pixels, `index` 0–3): the other three
    /// are kept. `false` when it is not a number or the engine refused it.
    @discardableResult
    func commitCropField(_ artID: String, index: Int, text: String) -> Bool {
        guard let image = imageRecord(artID), image.cropPx.count == 4, (0...3).contains(index) else { return false }
        guard let v = Double(text.trimmingCharacters(in: .whitespaces)), v.isFinite else {
            refuse("“\(text)” is not a number of pixels.")
            return false
        }
        var crop = image.cropPx
        crop[index] = v
        return setCrop(artID, crop)
    }

    /// Reset Crop: the whole image, at the scale it is shown at.
    @discardableResult
    func resetCrop(_ artID: String) -> Bool {
        guard let image = imageRecord(artID), image.px.count == 2 else { return false }
        return setCrop(artID, [0, 0, Double(image.px[0]), Double(image.px[1])], actionName: "Reset Crop")
    }

    /// Move or resize the image's box through `art.node.set`: X and Y keep
    /// the transform's rotation and scale, W and H set `size_pt` keeping the
    /// crop's aspect, so its pixels stay square on the page (as the CLI's
    /// `--width` does). One undo step named `actionName`.
    @discardableResult
    func setImageBox(_ artID: String, _ patch: LayoutImageBoxPatch, actionName: String) -> Bool {
        guard let json = patch.jsonText else { return true }
        return imageEdit(actionName) { try $0.artSet(artId: artID, patchJson: json) }
    }

    // MARK: Crop mode

    /// Double-click on the page at `viewPoint`: crop mode on the image there.
    /// `false` (and the click goes on as a click) over anything else.
    @discardableResult
    func enterCrop(atView viewPoint: CGPoint) -> Bool {
        guard let geometry = pageGeometry,
              let hit = hitItem(at: geometry.pagePoint(viewPoint), tolerancePt: Self.hitToleranceView / geometry.scale),
              pageItems.first(where: { $0.id == hit })?.kind == .image else { return false }
        selectItems([hit])
        return enterCrop(hit)
    }

    /// Crop mode on `artID`; `false`, with `errorMessage` saying why, for a
    /// locked, rotated or flipped image (its crop is typed in the inspector
    /// instead) or another kind.
    @discardableResult
    func enterCrop(_ artID: String) -> Bool {
        drag = nil
        guard let image = imageRecord(artID) else { return false }
        if image.locked { refuse("“\(image.name)” is locked: unlock it to crop it."); return false }
        guard let session = LayoutCrop(image) else {
            refuse("Crop handles need an image that is not rotated or flipped; type its crop in the inspector.")
            return false
        }
        crop = session
        clearError()
        return true
    }

    /// Leave crop mode; nothing is sent.
    func exitCrop() { crop = nil }

    /// Crop mode while its image is the selection: choosing another item
    /// (in Items on This Page, say) leaves it.
    var activeCrop: LayoutCrop? {
        guard let crop, document.state.selectedArtIDs == [crop.artID] else { return nil }
        return crop
    }

    /// After a page change (an undo, the CLI, the assistant): crop mode
    /// follows the image's crop as the engine now holds it, and ends when
    /// the image is gone, locked, turned or no longer selected. A running
    /// crop drag is left to finish.
    func refreshCrop() {
        guard let crop, crop.gesture == nil else { return }
        guard activeCrop != nil, let image = imageRecord(crop.artID), !image.locked,
              let next = LayoutCrop(image) else { self.crop = nil; return }
        if next != crop { self.crop = next }
    }

    /// A press in crop mode: on a crop handle it starts a crop drag (`true`);
    /// elsewhere crop mode ends and the press is an ordinary one (`false`).
    func beginCropDrag(at viewPoint: CGPoint) -> Bool {
        guard var session = activeCrop, let geometry = pageGeometry else { crop = nil; return false }
        let view = geometry.viewRect(session.pageRect(session.draft))
        let reach = LayoutSelectionDrawing.handleSize / 2 + 2
        let order: [LayoutHandle] = [.topLeft, .topRight, .bottomRight, .bottomLeft, .top, .right, .bottom, .left]
        guard let handle = order.first(where: { handle in
            let p = handle.point(in: view)
            return abs(Double(p.x - viewPoint.x)) <= reach && abs(Double(p.y - viewPoint.y)) <= reach
        }) else {
            crop = nil
            return false
        }
        session.begin(handle, at: geometry.pagePoint(viewPoint))
        crop = session
        return true
    }

    /// The pointer moved during a crop drag: only the overlay changes.
    func updateCropDrag(to viewPoint: CGPoint) {
        guard var session = crop, session.gesture != nil, let geometry = pageGeometry else { return }
        session.drag(to: geometry.pagePoint(viewPoint))
        crop = session
    }

    /// The button came up: one crop (one undo step) when the handles moved,
    /// none otherwise. Crop mode stays on, around the new crop.
    @discardableResult
    func commitCropDrag() -> Bool {
        guard var session = crop, session.gesture != nil else { return true }
        let draft = session.draft
        session.end()
        crop = session
        guard draft != session.cropPx else { return true }
        let accepted = setCrop(session.artID, draft)
        // Around the crop the engine now holds: moved and resized, or as it
        // was when it refused.
        if crop?.artID == session.artID, let image = imageRecord(session.artID) { crop = LayoutCrop(image) }
        return accepted
    }

    /// Escape in crop mode: a running crop drag goes with nothing sent, else
    /// crop mode ends. `false` outside crop mode.
    @discardableResult
    func cancelCrop() -> Bool {
        guard var session = activeCrop else { crop = nil; return false }
        if session.gesture != nil {
            session.end()
            crop = session
        } else {
            crop = nil
        }
        return true
    }

    // MARK: The canvas's pointer and Escape (#849 with crop mode and #852's contents mode)

    /// A press: crop mode's handles first, then contents mode's pan
    /// (#852), then #849's selection gestures.
    func pointerDown(at viewPoint: CGPoint, extend: Bool) {
        if crop != nil, beginCropDrag(at: viewPoint) { return }
        if frameContents != nil, beginContentsPan(at: viewPoint) { return }
        beginDrag(at: viewPoint, extend: extend)
    }

    func pointerDragged(to viewPoint: CGPoint, constrained: Bool) {
        if crop?.gesture != nil { updateCropDrag(to: viewPoint); return }
        if case .pan = frameContents?.gesture { updateContentsPan(to: viewPoint); return }
        updateDrag(to: viewPoint, constrained: constrained)
    }

    @discardableResult
    func pointerUp() -> Bool {
        if crop?.gesture != nil { return commitCropDrag() }
        if case .pan = frameContents?.gesture { return commitContentsPan() }
        return commitDrag()
    }

    /// Escape: crop mode's first, then contents mode's (#852), then #849's.
    @discardableResult
    func escape() -> Bool {
        if gradientHandles != nil {
            gradientHandles = nil
            return true
        }
        return cancelCrop() || cancelFrameContents() || cancelSelectionOrDrag()
    }

    /// What the overlay draws: crop mode's source and crop handles, or the
    /// selection.
    func overlayDrawing(_ geometry: LayoutPageGeometry) -> LayoutSelectionDrawing {
        // The anchor tool draws the edited path's nodes instead (#861).
        if tool == .anchor, anchorPath != nil { return LayoutSelectionDrawing() }
        if let contents = activeFrameContents { return frameContentsDrawing(contents, geometry: geometry) }
        guard let crop = activeCrop else { return selectionDrawing(geometry) }
        return LayoutSelectionDrawing.crop(crop, geometry: geometry)
    }

    private func imageEdit(_ actionName: String, _ edit: (Engine) throws -> Bool) -> Bool {
        var refused = false
        document.performEngineEdit(actionName, onError: { [weak self] error in
            refused = true; self?.fail(error)
        }, edit)
        if !refused { clearError() }
        return !refused
    }
}

/// A placed image as `Engine.art_image_get` reports it (`ImageRecord`,
/// `schemas/art.schema.json`): its node's box and transform, and its image
/// details: the asset (name, whether the package holds it, sha256), the
/// source's pixel size, the crop, the box's page size, the effective
/// resolution, the profile name and the file it was placed from.
struct LayoutImageRecord: Decodable, Equatable, Sendable {
    let id: String
    let name: String
    let locked: Bool
    /// `[a, b, c, d, e, f]`, the node's own transform: to the group it is
    /// in (#855), or to the page at the top level.
    let transform: [Double]
    /// `[a, b, c, d, e, f]` from the node's space to the page, through the
    /// groups it is in (`ImageDetails.page_transform`): what crop handles
    /// and the inspector's X and Y use.
    let pageTransform: [Double]
    /// The box in the node's own space, in points.
    let width: Double
    let height: Double
    let asset: String
    let linkedBookmark: String?
    let assetPresent: Bool
    let sha256: String
    /// `[width, height]` of the source in pixels.
    let px: [Int]
    /// `[x, y, w, h]` of the source pixels shown.
    let cropPx: [Double]
    /// `[width, height]` of the box on the page, in points.
    let sizePt: [Double]
    /// `[x, y]` source pixels per inch on the page.
    let effectivePpi: [Double]
    let profile: String?
    let sourceName: String

    /// The box's top-left corner on the page, in points.
    var x: Double { pageTransform.count == 6 ? pageTransform[4] : 0 }
    var y: Double { pageTransform.count == 6 ? pageTransform[5] : 0 }

    /// Whether the box lies along the page's axes, unflipped, through the
    /// groups it is in: what crop handles need.
    var isAxisAligned: Bool {
        let t = pageTransform
        return t.count == 6 && t[1] == 0 && t[2] == 0 && t[0] > 0 && t[3] > 0
    }

    /// The resolution below which a print is visibly soft: 150 ppi, half
    /// the usual 300.
    static let lowPpi = 150.0

    /// "300 ppi", or "300 × 240 ppi" when the axes differ by a pixel per
    /// inch or more.
    var ppiText: String {
        guard effectivePpi.count == 2 else { return "–" }
        let x = effectivePpi[0].rounded(), y = effectivePpi[1].rounded()
        return x == y ? "\(Int(x)) ppi" : "\(Int(x)) × \(Int(y)) ppi"
    }

    /// Whether either axis is under `lowPpi`.
    var isLowResolution: Bool { effectivePpi.contains { $0 < Self.lowPpi } }

    /// "1890 × 1260 px".
    var pixelsText: String { px.count == 2 ? "\(px[0]) × \(px[1]) px" : "–" }

    private enum CodingKeys: String, CodingKey { case node, image }
    private enum NodeKeys: String, CodingKey { case id, name, locked, transform, kind }
    private enum KindKeys: String, CodingKey { case w, h, link }
    private struct SourceLink: Decodable { let bookmark: String }
    private enum ImageKeys: String, CodingKey {
        case asset, sha256, px, profile
        case assetPresent = "asset_present", cropPx = "crop_px", sizePt = "size_pt"
        case effectivePpi = "effective_ppi", sourceName = "source_name", pageTransform = "page_transform"
    }

    init(from decoder: any Decoder) throws {
        let record = try decoder.container(keyedBy: CodingKeys.self)
        let node = try record.nestedContainer(keyedBy: NodeKeys.self, forKey: .node)
        let kind = try node.nestedContainer(keyedBy: KindKeys.self, forKey: .kind)
        let image = try record.nestedContainer(keyedBy: ImageKeys.self, forKey: .image)
        id = try node.decode(String.self, forKey: .id)
        name = try node.decode(String.self, forKey: .name)
        locked = try node.decode(Bool.self, forKey: .locked)
        transform = try node.decode([Double].self, forKey: .transform)
        width = try kind.decode(Double.self, forKey: .w)
        height = try kind.decode(Double.self, forKey: .h)
        asset = try image.decode(String.self, forKey: .asset)
        linkedBookmark = try kind.decodeIfPresent(SourceLink.self, forKey: .link)?.bookmark
        assetPresent = try image.decode(Bool.self, forKey: .assetPresent)
        sha256 = try image.decode(String.self, forKey: .sha256)
        px = try image.decode([Int].self, forKey: .px)
        cropPx = try image.decode([Double].self, forKey: .cropPx)
        sizePt = try image.decode([Double].self, forKey: .sizePt)
        effectivePpi = try image.decode([Double].self, forKey: .effectivePpi)
        profile = try image.decodeIfPresent(String.self, forKey: .profile)
        sourceName = try image.decode(String.self, forKey: .sourceName)
        pageTransform = try image.decode([Double].self, forKey: .pageTransform)
    }

    static func decode(_ json: String) -> LayoutImageRecord? {
        try? JSONDecoder().decode(LayoutImageRecord.self, from: Data(json.utf8))
    }

    /// A pixel count as typed and shown: whole pixels without a decimal
    /// point, others to two decimals.
    static func formatPixels(_ v: Double) -> String {
        v == v.rounded() ? String(Int(v)) : String(format: "%.2f", v)
    }
}

/// Crop mode on one placed image (#874): where its source pixels lie on the
/// page, the crop the engine holds and the one a handle drag would leave.
/// Pure: the engine owns the crop, so this only computes the draft the
/// overlay draws and `commitCropDrag` sends.
struct LayoutCrop: Equatable, Sendable {
    struct Gesture: Equatable, Sendable {
        let handle: LayoutHandle
        let start: CGPoint
    }

    let artID: String
    /// `[width, height]` of the source in pixels.
    let px: [Double]
    /// The page point of source pixel (0, 0), and page points per pixel.
    let origin: CGPoint
    let scaleX: Double
    let scaleY: Double
    /// The crop the engine holds.
    let cropPx: [Double]
    /// The crop the handles show: `cropPx` until a drag moves them.
    private(set) var draft: [Double]
    private(set) var gesture: Gesture?

    /// `nil` for a rotated or flipped image, or one without a usable crop.
    init?(_ image: LayoutImageRecord) {
        guard image.isAxisAligned, image.px.count == 2, image.cropPx.count == 4,
              image.cropPx[2] > 0, image.cropPx[3] > 0 else { return nil }
        let t = image.pageTransform
        let sx = image.width * t[0] / image.cropPx[2], sy = image.height * t[3] / image.cropPx[3]
        guard sx.isFinite, sy.isFinite, sx > 0, sy > 0 else { return nil }
        artID = image.id
        px = image.px.map(Double.init)
        scaleX = sx
        scaleY = sy
        origin = CGPoint(x: t[4] - image.cropPx[0] * sx, y: t[5] - image.cropPx[1] * sy)
        cropPx = image.cropPx
        draft = image.cropPx
    }

    /// A crop `[x, y, w, h]` on the page, in page points.
    func pageRect(_ c: [Double]) -> CGRect {
        CGRect(x: Double(origin.x) + c[0] * scaleX, y: Double(origin.y) + c[1] * scaleY,
               width: c[2] * scaleX, height: c[3] * scaleY)
    }

    /// The whole source on the page.
    var sourceRect: CGRect { pageRect([0, 0, px[0], px[1]]) }

    mutating func begin(_ handle: LayoutHandle, at point: CGPoint) {
        gesture = Gesture(handle: handle, start: point)
        draft = cropPx
    }

    /// The pointer at `point` (page points): the dragged edges follow it.
    mutating func drag(to point: CGPoint) {
        guard let gesture else { return }
        let dx = (Double(point.x) - Double(gesture.start.x)) / scaleX
        let dy = (Double(point.y) - Double(gesture.start.y)) / scaleY
        draft = Self.moved(cropPx, handle: gesture.handle, dxPx: dx, dyPx: dy, px: px)
    }

    mutating func end() {
        gesture = nil
        draft = cropPx
    }

    /// `crop` with the edges `handle` holds moved by `dxPx`, `dyPx` source
    /// pixels, to whole pixels, inside the source and at least one pixel a
    /// side; the other edges stay.
    static func moved(_ crop: [Double], handle: LayoutHandle, dxPx: Double, dyPx: Double, px: [Double]) -> [Double] {
        var left = crop[0], top = crop[1], right = crop[0] + crop[2], bottom = crop[1] + crop[3]
        switch handle.unit.x {
        case 0: left = min(max(0, (left + dxPx).rounded()), right - 1)
        case 1: right = max(min(px[0], (right + dxPx).rounded()), left + 1)
        default: break
        }
        switch handle.unit.y {
        case 0: top = min(max(0, (top + dyPx).rounded()), bottom - 1)
        case 1: bottom = max(min(px[1], (bottom + dyPx).rounded()), top + 1)
        default: break
        }
        return [left, top, right - left, bottom - top]
    }
}

/// A change to an image's box through `art.node.set` (`ArtPatch`): its
/// top-left corner on the page (`transform` with its linear part kept) or
/// its size on the page (`size_pt`, keeping the crop's aspect). Values are
/// page points; the patch is in the node's own space, through the groups
/// it is in (#855).
struct LayoutImageBoxPatch: Equatable, Sendable {
    var transform: [Double]?
    var size: [Double]?

    static func x(_ x: Double, of i: LayoutImageRecord) -> LayoutImageBoxPatch { .init(transform: moved(i, x: x, y: i.y)) }
    static func y(_ y: Double, of i: LayoutImageRecord) -> LayoutImageBoxPatch { .init(transform: moved(i, x: i.x, y: y)) }

    /// `w` points wide on the page; the height follows the crop's aspect.
    static func width(_ w: Double, of i: LayoutImageRecord) -> LayoutImageBoxPatch {
        guard let (sx, sy) = pageScale(i), i.cropPx.count == 4, i.cropPx[2] > 0 else { return .init() }
        return .init(size: [w / sx, w * i.cropPx[3] / i.cropPx[2] / sy])
    }

    /// `h` points high on the page; the width follows the crop's aspect.
    static func height(_ h: Double, of i: LayoutImageRecord) -> LayoutImageBoxPatch {
        guard let (sx, sy) = pageScale(i), i.cropPx.count == 4, i.cropPx[3] > 0 else { return .init() }
        return .init(size: [h * i.cropPx[2] / i.cropPx[3] / sx, h / sy])
    }

    /// Fit the current crop without changing source pixels, aspect or its group.
    static func fit(_ image: LayoutImageRecord, on page: [Double]) -> Self? {
        guard page.count == 2, image.isAxisAligned, image.cropPx.count == 4,
              page.allSatisfy({ $0.isFinite && $0 > 0 }) else { return nil }
        let w = image.cropPx[2], h = image.cropPx[3]
        guard w > 0, h > 0, w.isFinite, h.isFinite else { return nil }
        let scale = min(page[0] / w, page[1] / h)
        guard let size = width(w * scale, of: image).size,
              let transform = moved(image, x: (page[0] - w * scale) / 2, y: (page[1] - h * scale) / 2)
        else { return nil }
        return .init(transform: transform, size: size)
    }

    /// Page points per point of the node's box, across and down.
    private static func pageScale(_ i: LayoutImageRecord) -> (Double, Double)? {
        let t = i.pageTransform
        guard t.count == 6 else { return nil }
        let sx = hypot(t[0], t[1]), sy = hypot(t[2], t[3])
        guard sx.isFinite, sy.isFinite, sx > 0, sy > 0 else { return nil }
        return (sx, sy)
    }

    /// The node's transform with its corner at page point (`x`, `y`): the
    /// page offset taken back through the groups' linear part,
    /// `L · W⁻¹ · d` for the node's own `L` and page `W`.
    private static func moved(_ i: LayoutImageRecord, x: Double, y: Double) -> [Double]? {
        let l = i.transform, w = i.pageTransform
        guard l.count == 6, w.count == 6 else { return nil }
        let dx = x - w[4], dy = y - w[5]
        if l == w { return Array(l[0..<4]) + [x, y] }
        let det = w[0] * w[3] - w[2] * w[1]
        guard det != 0, det.isFinite else { return nil }
        // W⁻¹ · d, then L · that.
        let ux = (w[3] * dx - w[2] * dy) / det, uy = (-w[1] * dx + w[0] * dy) / det
        let lx = l[0] * ux + l[2] * uy, ly = l[1] * ux + l[3] * uy
        return Array(l[0..<4]) + [l[4] + lx, l[5] + ly]
    }

    var jsonText: String? {
        var object: [String: Any] = [:]
        if let transform, transform.count == 6 { object["transform"] = transform }
        if let size, size.count == 2 { object["size_pt"] = size }
        guard !object.isEmpty,
              let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return nil }
        return String(data: data, encoding: .utf8)
    }
}

extension LayoutSelectionDrawing {
    /// Crop mode's drawing: the whole source dimmed and dashed, and the
    /// crop (or the draft a handle drag would leave) with its eight handles.
    static func crop(_ crop: LayoutCrop, geometry g: LayoutPageGeometry) -> LayoutSelectionDrawing {
        var drawing = LayoutSelectionDrawing()
        let view = g.viewRect(crop.pageRect(crop.draft))
        drawing.source = g.viewRect(crop.sourceRect)
        drawing.bounds = view
        drawing.handles = LayoutHandle.allCases.map { handleRect($0.point(in: view)) }
        return drawing
    }
}
