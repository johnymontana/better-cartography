// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import QuartzCore
import SwiftUI

/// What the selection overlay draws, in view points (y down): each selected
/// item's box, the selection's bounds with its eight handles, and during a
/// gesture the moved or scaled outline or the marquee. Pure, so tests read
/// it without a window.
struct LayoutSelectionDrawing: Equatable {
    var items: [CGRect] = []
    var bounds: CGRect?
    var handles: [CGRect] = []
    var preview: CGRect?
    var marquee: CGRect?
    /// Crop mode (#874): the whole source image, around the crop's handles.
    var source: CGRect?
    /// Contents mode (#852): the frame's heavier edge, drawn without
    /// handles while a drag pans its map.
    var contentsEdge: CGRect?
    var contentsTurn: CGAffineTransform = .identity

    /// The side of a handle's square, in view points.
    static let handleSize = 7.0

    static func handleRect(_ center: CGPoint) -> CGRect {
        CGRect(x: Double(center.x) - handleSize / 2, y: Double(center.y) - handleSize / 2,
               width: handleSize, height: handleSize)
    }

    /// The drawing of `selection` and `drag` on a page placed by `geometry`.
    static func make(selection: LayoutPageSelection, drag: LayoutDrag?, geometry g: LayoutPageGeometry) -> LayoutSelectionDrawing {
        var drawing = LayoutSelectionDrawing()
        drawing.marquee = drag?.marquee.map { g.viewRect($0) }
        guard let bounds = selection.bounds else { return drawing }
        if selection.items.count > 1 { drawing.items = selection.items.map { g.viewRect($0.bounds) } }
        let view = g.viewRect(bounds)
        drawing.bounds = view
        drawing.handles = LayoutHandle.allCases.map { handleRect($0.point(in: view)) }
        drawing.preview = drag?.preview.map { g.viewRect($0) }
        return drawing
    }
}

extension LayoutPageGeometry {
    /// A page point in the view: the trim box's corner plus the point at
    /// the scale (ADR 0015's page space, y down, like the view).
    func viewPoint(_ p: CGPoint) -> CGPoint {
        CGPoint(x: Double(trim.minX) + Double(p.x) * scale, y: Double(trim.minY) + Double(p.y) * scale)
    }

    /// A view point on the page: `(p − trim.origin) / scale`.
    func pagePoint(_ p: CGPoint) -> CGPoint {
        CGPoint(x: (Double(p.x) - Double(trim.minX)) / scale, y: (Double(p.y) - Double(trim.minY)) / scale)
    }

    func viewRect(_ r: CGRect) -> CGRect {
        let o = viewPoint(r.origin)
        return CGRect(x: o.x, y: o.y, width: Double(r.width) * scale, height: Double(r.height) * scale)
    }
}

/// A transparent, event-transparent layer over the Layout canvas (#849),
/// as `LabelOverlayView` is over the map: the selection's bounds and
/// handles, and the live outline of a move or resize. It draws only; the
/// pasteboard view under it takes the pointer.
final class LayoutSelectionOverlayView: NSView {
    private let items = CAShapeLayer()
    private let outline = CAShapeLayer()
    private let preview = CAShapeLayer()
    private let marquee = CAShapeLayer()
    private let handles = CAShapeLayer()
    private let source = CAShapeLayer()
    private let contents = CAShapeLayer()
    private(set) var drawing = LayoutSelectionDrawing()
    override var isFlipped: Bool { true }
    override var isOpaque: Bool { false }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        for layer in [items, outline, preview, marquee] { layer.fillColor = nil }
        items.lineWidth = 0.75
        items.lineDashPattern = [2, 2]
        outline.lineWidth = 1.2
        preview.lineWidth = 1
        preview.lineDashPattern = [4, 3]
        marquee.lineWidth = 1
        marquee.lineDashPattern = [3, 3]
        handles.lineWidth = 1.2
        source.lineWidth = 1
        source.lineDashPattern = [4, 3]
        // #852: board 19's heavier frame edge in contents mode.
        contents.fillColor = nil
        contents.lineWidth = Self.contentsEdgeWidth
        for layer in [source, items, outline, preview, marquee, handles, contents] { self.layer?.addSublayer(layer) }
        setAccessibilityElement(false)
    }
    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    func show(_ drawing: LayoutSelectionDrawing) {
        guard drawing != self.drawing else { return }
        self.drawing = drawing
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let accent = NSColor.controlAccentColor.cgColor
        items.strokeColor = accent
        outline.strokeColor = accent
        preview.strokeColor = accent
        marquee.strokeColor = NSColor.secondaryLabelColor.cgColor
        marquee.fillColor = NSColor.controlAccentColor.withAlphaComponent(0.08).cgColor
        handles.strokeColor = accent
        handles.fillColor = NSColor.white.cgColor
        items.path = Self.path(drawing.items)
        outline.path = drawing.bounds.map { CGPath(rect: $0, transform: nil) }
        var turn = drawing.contentsTurn
        preview.path = drawing.preview.map { CGPath(rect: $0, transform: &turn) }
        marquee.path = drawing.marquee.map { CGPath(rect: $0, transform: nil) }
        handles.path = Self.path(drawing.handles)
        // Crop mode: the source outside the crop is veiled, the crop clear.
        source.strokeColor = NSColor.secondaryLabelColor.cgColor
        source.fillColor = NSColor.black.withAlphaComponent(0.18).cgColor
        source.fillRule = .evenOdd
        source.path = drawing.source.map { rect in
            let path = CGMutablePath()
            path.addRect(rect)
            if let crop = drawing.bounds { path.addRect(crop) }
            return path
        }
        contents.strokeColor = accent
        contents.path = drawing.contentsEdge.map { CGPath(rect: $0, transform: &turn) }
        CATransaction.commit()
    }

    /// The width of the contents-mode edge, in view points (#852).
    static let contentsEdgeWidth = 2.5

    private static func path(_ rects: [CGRect]) -> CGPath? {
        guard !rects.isEmpty else { return nil }
        let path = CGMutablePath()
        for rect in rects { path.addRect(rect) }
        return path
    }
}

/// The selection overlay in `LayoutPageCanvas`'s stack, over the artwork
/// and the guides.
@MainActor
struct LayoutSelectionOverlay: NSViewRepresentable {
    let drawing: LayoutSelectionDrawing

    func makeNSView(context: Context) -> LayoutSelectionOverlayView {
        let view = LayoutSelectionOverlayView(frame: .zero)
        view.show(drawing)
        return view
    }

    func updateNSView(_ view: LayoutSelectionOverlayView, context: Context) {
        view.show(drawing)
    }
}
