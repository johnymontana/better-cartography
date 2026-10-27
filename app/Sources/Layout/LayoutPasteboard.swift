// Better Cartography — proprietary, see app/LICENSE.
import CoreGraphics
import Foundation

/// What the Layout canvas draws of one page, as `Engine.page_scene` reports
/// it (`PageScene`, `schemas/art.schema.json`): the nodes and paths of the
/// display list the export draws, and their bounds in page points. The app
/// reads it for tests and VoiceOver; the drawing itself is the engine's.
struct LayoutPageScene: Decodable, Equatable, Sendable {
    let pageId: String
    let sizePt: [Double]
    /// The nodes drawn: visible nodes that paint, bottom first.
    let itemCount: Int
    let pathCount: Int
    /// `[min_x, min_y, max_x, max_y]` from the trim box's top-left, y down;
    /// `nil` when nothing is drawn.
    let boundsPt: [Double]?

    enum CodingKeys: String, CodingKey {
        case pageId = "page_id", sizePt = "size_pt", itemCount = "item_count"
        case pathCount = "path_count", boundsPt = "bounds_pt"
    }

    /// The engine's JSON, or `nil` when it cannot be read.
    static func decode(_ json: String) -> LayoutPageScene? {
        try? JSONDecoder().decode(LayoutPageScene.self, from: Data(json.utf8))
    }

    /// "1 item", "3 items", "no artwork", for VoiceOver.
    var spokenItems: String {
        switch itemCount {
        case 0: "no artwork"
        case 1: "1 item"
        default: "\(itemCount) items"
        }
    }
}

/// The pasteboard's zoom and pan (#843): presentation only, never saved and
/// never an undo step. `zoom` is view points per page point (100 % is one
/// point per point); `nil` is Fit Page, which follows the view's size.
/// `pan` moves the trim box's centre off the view's centre, in view points.
struct LayoutPasteboard: Equatable, Sendable {
    var zoom: Double?
    var pan = CGSize.zero

    /// The zoom range, 5 % to 1600 %: an A0 sheet fits a small window at the
    /// bottom; the engine draws up to 128 texture pixels per point.
    static let zoomRange = 0.05...16.0
    /// ⌘+ and ⌘− step through these.
    static let stops: [Double] = [0.05, 0.1, 0.25, 0.5, 0.75, 1, 1.5, 2, 3, 4, 6, 8, 12, 16]

    static let fit = LayoutPasteboard()

    var isFit: Bool { zoom == nil }

    /// The page placed in a view of `size`: fitted, or at `zoom` moved by
    /// `pan`. `nil` when the view or the page has no area.
    func geometry(_ page: LayoutPageSummary, in size: CGSize) -> LayoutPageGeometry? {
        guard let zoom else { return LayoutPageGeometry.fit(page, in: size) }
        return LayoutPageGeometry.place(page, in: size, scale: zoom, pan: pan)
    }

    /// The zoom shown: `zoom`, or the fit's scale.
    func effectiveZoom(_ page: LayoutPageSummary, in size: CGSize) -> Double? {
        zoom ?? LayoutPageGeometry.fit(page, in: size)?.scale
    }

    /// "50 %": the zoom shown, to a whole percent.
    func percentText(_ page: LayoutPageSummary, in size: CGSize) -> String {
        guard let z = effectiveZoom(page, in: size) else { return "—" }
        return "\(Int((z * 100).rounded())) %"
    }

    /// Zoomed to `newZoom` (clamped) keeping the page point under `anchor`
    /// (view points from the top left) where it is.
    func zoomed(to newZoom: Double, at anchor: CGPoint, page: LayoutPageSummary, in size: CGSize) -> LayoutPasteboard {
        guard let current = geometry(page, in: size), newZoom.isFinite else { return self }
        let target = min(max(newZoom, Self.zoomRange.lowerBound), Self.zoomRange.upperBound)
        // The page point under the anchor, from the trim box's centre.
        let cx = (Double(anchor.x) - Double(current.trim.midX)) / current.scale
        let cy = (Double(anchor.y) - Double(current.trim.midY)) / current.scale
        let centre = CGPoint(x: Double(size.width) / 2, y: Double(size.height) / 2)
        return LayoutPasteboard(zoom: target, pan: CGSize(width: Double(anchor.x) - Double(centre.x) - cx * target,
                                                          height: Double(anchor.y) - Double(centre.y) - cy * target))
    }

    /// The next stop in (⌘+) or out (⌘−), about the view's centre.
    func stepped(in zoomIn: Bool, page: LayoutPageSummary, size: CGSize) -> LayoutPasteboard {
        guard let z = effectiveZoom(page, in: size) else { return self }
        let next = zoomIn ? Self.stops.first { $0 > z * 1.001 } ?? Self.zoomRange.upperBound
                          : Self.stops.last { $0 < z / 1.001 } ?? Self.zoomRange.lowerBound
        return zoomed(to: next, at: CGPoint(x: size.width / 2, y: size.height / 2), page: page, in: size)
    }

    /// A pinch of `magnification` (AppKit's: 0.1 is 10 % larger) at `anchor`.
    func magnified(by magnification: Double, at anchor: CGPoint, page: LayoutPageSummary, in size: CGSize) -> LayoutPasteboard {
        guard let z = effectiveZoom(page, in: size) else { return self }
        return zoomed(to: z * (1 + magnification), at: anchor, page: page, in: size)
    }

    /// Scrolled by `dx`, `dy` view points (natural direction applied).
    func panned(dx: Double, dy: Double, page: LayoutPageSummary, in size: CGSize) -> LayoutPasteboard {
        guard let z = effectiveZoom(page, in: size) else { return self }
        // Fit Page has no pan; the first scroll starts from the fitted place.
        let start = zoom == nil ? CGSize.zero : pan
        return LayoutPasteboard(zoom: z, pan: CGSize(width: start.width + dx, height: start.height + dy))
    }
}

extension LayoutPageGeometry {
    /// The page at `scale` view points per page point, its trim box centred
    /// in the view and moved by `pan`. `nil` when the view or the page has
    /// no area or the scale is not positive.
    static func place(_ page: LayoutPageSummary, in size: CGSize, scale: Double, pan: CGSize) -> LayoutPageGeometry? {
        let w = page.width, h = page.height, b = max(0, page.bleedPt)
        guard w > 0, h > 0, size.width > 0, size.height > 0, scale.isFinite, scale > 0 else { return nil }
        let trim = CGRect(x: (Double(size.width) - w * scale) / 2 + Double(pan.width),
                          y: (Double(size.height) - h * scale) / 2 + Double(pan.height),
                          width: w * scale, height: h * scale)
        let top = page.margin(.top) * scale, right = page.margin(.right) * scale
        let bottom = page.margin(.bottom) * scale, left = page.margin(.left) * scale
        let margins = CGRect(x: trim.minX + left, y: trim.minY + top,
                             width: max(0, trim.width - left - right), height: max(0, trim.height - top - bottom))
        return LayoutPageGeometry(scale: scale, trim: trim, margins: margins,
                                  bleed: trim.insetBy(dx: -b * scale, dy: -b * scale))
    }

    /// What the engine draws the artwork with (`Engine.render_page_into_texture`):
    /// texture pixels per page point and the trim box's top-left corner in
    /// texture pixels, for a texture of `pixelsPerPoint` pixels per view
    /// point. The guides use the same `scale` and `trim`, so the artwork
    /// stays on them at every zoom.
    func artworkTransform(pixelsPerPoint: Double) -> (zoom: Double, offset: CGPoint) {
        (scale * pixelsPerPoint, CGPoint(x: Double(trim.minX) * pixelsPerPoint, y: Double(trim.minY) * pixelsPerPoint))
    }
}
