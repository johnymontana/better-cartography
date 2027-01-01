// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// A proof has its own sheet cursor and camera. In particular a navigator
/// selection must never drive LayoutWorkspaceModel.select (which drops the
/// live frame tool, selection and pasteboard).
@MainActor @Observable
final class StudioProofSession {
    /// Do not invalidate the editor’s plate cache by navigating another sheet.
    let plates = LayoutSeparations()
    let terrainProof = StudioTerrainProof()
    /// Resume the author's exact choices once after a trip to Preflight.
    /// The destination and all approvals stay with their original owners.
    var pendingTerrainExport: (key: LayoutPageTerrain.Key, settings: TerrainExportSettings)?
    let origin: StudioMode
    let entryPage: String?
    let frame: String?
    private(set) var layoutAvailable: Bool
    let mapSize: CGSize
    private(set) var pageID: String?
    var pageCamera = LayoutPasteboard.fit
    var printReview = false {
        didSet {
            if printReview && !oldValue {
                previousMask = plates.hidden
                previousOverprint = plates.overprint
            }
        }
    }
    private var previousMask = Set<String>()
    private var previousOverprint = false
    var check: StudioPreflight?
    var showPreflight = false
    // One immutable print capture follows this visit and is released
    // when leaving Print Review, even if the inspector remains visible.
    var printCapture: StudioPrintCapture?
    var proofPair = false
    var inspectDocument = false
    var vision = StudioVision.normal

    func endPrintReview() {
        guard printReview else { return }
        endPan()
        printReview = false
        printCapture = nil
        inspectDocument = false
        proofPair = false
        vision = .normal
        plates.hidden = previousMask
        plates.overprint = previousOverprint
    }

    var mapCamera = ProofMapCamera()
    var comparing = false { didSet { if !comparing { detail = false } } }
    // Several page changes can coalesce into a single SwiftUI update.
    // A new visit must render and publish again even on the same page.
    private(set) var detailVisit = UUID()
    var detail = false {
        didSet {
            if !detail {
                detailVisit = UUID()
                displayedDetail = nil
                endDetailDrag()
            }
        }
    }
    var displayedDetail: StudioDisplayedDetail?
    private(set) var detailDragging = false
    private(set) var detailCancelled = false

    func beginDetailDrag() { detailDragging = true }
    func endDetailDrag() { detailDragging = false; detailCancelled = false }

    func candidateVisible(_ operation: String, _ variant: String) -> Bool {
        guard comparing else { return false }
        guard detail else { return true }
        guard let shown = displayedDetail, !detailDragging else { return false }
        return shown.crop.page == pageID && shown.crop.operation == operation && shown.variant == variant
    }
    var size = CGSize.zero
    private var panStart: (LayoutPasteboard, ProofMapCamera)?
    private var panCancelled = false

    func canNavigate(_ step: Int, model: LayoutWorkspaceModel) -> Bool {
        guard panStart == nil, !comparing, !terrainProof.open else { return false }
        if let pageID {
            guard layoutAvailable, let page = model.pages.first(where: { $0.id == pageID }),
                  let scale = pageCamera.effectiveZoom(page, in: size) else { return false }
            return step == 0 || (step > 0 ? scale < LayoutPasteboard.zoomRange.upperBound
                                         : scale > LayoutPasteboard.zoomRange.lowerBound)
        }
        return !model.document.state.layers.isEmpty && (step == 0 || (step > 0 ? mapCamera.zoom < 16 : mapCamera.zoom > 1))
    }

    func pan(by delta: CGSize, page: LayoutPageSummary?) {
        guard !panCancelled else { return }
        if panStart == nil { panStart = (pageCamera, mapCamera) }
        guard let (start, mapStart) = panStart else { return }
        if let page, page.id == pageID {
            pageCamera = start.panned(dx: delta.width, dy: delta.height, page: page, in: size)
        } else if pageID == nil, mapStart.zoom > 1 {
            let scale = min((size.width - 56) / max(1, mapSize.width), (size.height - 56) / max(1, mapSize.height))
            let width = max(1, mapSize.width * scale * mapStart.zoom)
            let height = max(1, mapSize.height * scale * mapStart.zoom)
            mapCamera = ProofMapCamera(zoom: mapStart.zoom, center: CGPoint(
                x: mapStart.center.x - delta.width / width, y: mapStart.center.y - delta.height / height))
        }
    }

    @discardableResult func cancelPan() -> Bool {
        if detailDragging { detailCancelled = true; return true }
        guard let panStart else { return false }
        (pageCamera, mapCamera) = panStart
        panCancelled = true
        return true
    }

    func endPan() {
        panStart = nil
        panCancelled = false
    }

    init(origin: StudioMode, pageID: String?, frame: String?, layoutAvailable: Bool, mapSize: CGSize) {
        self.origin = origin
        entryPage = pageID
        self.pageID = pageID
        self.frame = frame
        self.layoutAvailable = layoutAvailable
        self.mapSize = mapSize
    }

    func setLayoutAvailable(_ enabled: Bool) {
        layoutAvailable = enabled
        if !enabled { choose(nil) }
    }

    func choose(_ id: String?) {
        guard id != pageID, id == nil || layoutAvailable else { return }
        terrainProof.close()
        endPan()
        comparing = false
        if id == nil {
            endPrintReview()
        } else {
            plates.hidden = []
            previousMask = []
            inspectDocument = false
        }
        pageID = id
        fit()
    }

    func fit() {
        pageCamera = .fit
        mapCamera = ProofMapCamera()
    }

    func zoom(_ closer: Bool, page: LayoutPageSummary?) {
        if let page, page.id == pageID {
            pageCamera = pageCamera.stepped(in: closer, page: page, size: size)
        } else if pageID == nil {
            mapCamera.step(closer)
        }
    }

    /// Top-left origin, fractions of trim or original map extent.
    func inspect(_ point: CGPoint, page: LayoutPageSummary?, preserveZoom: Bool = false) {
        if let page, page.id == pageID, let fit = LayoutPageGeometry.fit(page, in: size) {
            let defaultScale = min(LayoutPasteboard.zoomRange.upperBound,
                                   max(LayoutPasteboard.zoomRange.lowerBound, fit.scale * 3))
            let scale = preserveZoom ? (pageCamera.zoom ?? defaultScale) : defaultScale
            pageCamera = LayoutPasteboard(zoom: scale,
                pan: CGSize(width: (0.5 - point.x) * page.width * scale,
                            height: (0.5 - point.y) * page.height * scale))
        } else if pageID == nil {
            mapCamera = ProofMapCamera(zoom: preserveZoom && mapCamera.zoom > 1 ? mapCamera.zoom : 3, center: point)
        }
    }
}

/// Request a new bounded map region. Never scale the previous preview or
/// write the camera back into the editor.
struct ProofMapCamera: Hashable {
    private(set) var zoom: Double
    private(set) var center: CGPoint

    init(zoom: Double = 1, center: CGPoint = CGPoint(x: 0.5, y: 0.5)) {
        self.zoom = max(1, min(16, zoom))
        let radius = 0.5 / self.zoom
        self.center = CGPoint(x: min(1 - radius, max(radius, center.x)),
                              y: min(1 - radius, max(radius, center.y)))
    }

    mutating func step(_ closer: Bool) {
        let next = closer ? LayoutPasteboard.stops.first { $0 > zoom } ?? 16
                          : LayoutPasteboard.stops.last { $0 < zoom } ?? 1
        self = Self(zoom: next, center: center)
    }

    func region(_ bounds: ViewExtent) -> ViewExtent {
        guard zoom != 1 else { return bounds }
        let width = bounds.maxX - bounds.minX, height = bounds.maxY - bounds.minY
        let x = bounds.minX + width * center.x
        let y = bounds.maxY - height * center.y
        return ViewExtent(minX: x - width / (2 * zoom), minY: y - height / (2 * zoom),
                          maxX: x + width / (2 * zoom), maxY: y + height / (2 * zoom))
    }
}
