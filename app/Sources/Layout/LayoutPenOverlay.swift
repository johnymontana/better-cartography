// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import QuartzCore
import SwiftUI

/// What the pen overlay draws of a draft, in view points (y down): the
/// placed segments, the dashed segment to the pointer, each node's anchor
/// (a square for a corner, a diamond for a symmetric node, as board 07's
/// legend has them), the symmetric nodes' handle lines and handle dots, and
/// the first node filled when a click there would close the path. Pure, so
/// tests read it without a window.
struct LayoutPenDrawing: Equatable {
    var path: CGPath?
    var rubberBand: CGPath?
    var corners: [CGRect] = []
    var diamonds: [CGPoint] = []
    var handleLines: [(CGPoint, CGPoint)] = []
    var handleDots: [CGPoint] = []
    /// The first node, marked with a filled dot: a click under the pointer
    /// would close the path.
    var closeTarget: CGPoint?

    static let cornerSize = 8.0
    static let diamondRadius = 5.5
    static let handleDotSize = 7.0

    static func == (a: LayoutPenDrawing, b: LayoutPenDrawing) -> Bool {
        a.path == b.path && a.rubberBand == b.rubberBand && a.corners == b.corners && a.diamonds == b.diamonds
            && a.handleLines.elementsEqual(b.handleLines, by: { $0.0 == $1.0 && $0.1 == $1.1 })
            && a.handleDots == b.handleDots && a.closeTarget == b.closeTarget
    }

    var isEmpty: Bool { path == nil && corners.isEmpty && diamonds.isEmpty }

    /// The drawing of `draft` on a page placed by `g`; `tolerancePt` is how
    /// near the first node the pointer closes the path.
    static func make(draft: LayoutPenDraft, geometry g: LayoutPageGeometry, tolerancePt: Double) -> LayoutPenDrawing {
        var drawing = LayoutPenDrawing()
        guard let first = draft.nodes.first else { return drawing }
        let path = CGMutablePath()
        path.move(to: g.viewPoint(first.p))
        for (a, b) in zip(draft.nodes, draft.nodes.dropFirst()) {
            addSegment(path, from: a, to: b.p, inHandle: b.inHandle, geometry: g)
        }
        drawing.path = draft.nodes.count > 1 ? path : nil
        if let pointer = draft.rubberBand, let last = draft.nodes.last {
            let band = CGMutablePath()
            band.move(to: g.viewPoint(last.p))
            if draft.closesAt(pointer, tolerancePt: tolerancePt) {
                addSegment(band, from: last, to: first.p, inHandle: first.inHandle, geometry: g)
                drawing.closeTarget = g.viewPoint(first.p)
            } else {
                addSegment(band, from: last, to: pointer, inHandle: nil, geometry: g)
            }
            drawing.rubberBand = band
        }
        for node in draft.nodes {
            let v = g.viewPoint(node.p)
            if let out = node.out, let inHandle = node.inHandle {
                drawing.diamonds.append(v)
                for h in [inHandle, out] {
                    let hv = g.viewPoint(h)
                    drawing.handleLines.append((v, hv))
                    drawing.handleDots.append(hv)
                }
            } else {
                drawing.corners.append(CGRect(x: Double(v.x) - cornerSize / 2, y: Double(v.y) - cornerSize / 2,
                                              width: cornerSize, height: cornerSize))
            }
        }
        return drawing
    }

    /// A segment from node `a` to `p`: a line between two corners, else a
    /// cubic through `a`'s out handle and `inHandle`.
    private static func addSegment(_ path: CGMutablePath, from a: LayoutPenNode, to p: CGPoint, inHandle: CGPoint?,
                                   geometry g: LayoutPageGeometry) {
        if a.out == nil, inHandle == nil {
            path.addLine(to: g.viewPoint(p))
        } else {
            path.addCurve(to: g.viewPoint(p), control1: g.viewPoint(a.out ?? a.p), control2: g.viewPoint(inHandle ?? p))
        }
    }

    static func diamond(_ c: CGPoint) -> CGPath {
        let r = diamondRadius, path = CGMutablePath()
        path.move(to: CGPoint(x: Double(c.x), y: Double(c.y) - r))
        path.addLine(to: CGPoint(x: Double(c.x) + r, y: Double(c.y)))
        path.addLine(to: CGPoint(x: Double(c.x), y: Double(c.y) + r))
        path.addLine(to: CGPoint(x: Double(c.x) - r, y: Double(c.y)))
        path.closeSubpath()
        return path
    }

    static func dot(_ c: CGPoint) -> CGRect {
        CGRect(x: Double(c.x) - handleDotSize / 2, y: Double(c.y) - handleDotSize / 2,
               width: handleDotSize, height: handleDotSize)
    }
}

/// A transparent, event-transparent layer over the Layout canvas that draws
/// the pen's draft (#858), as `LayoutSelectionOverlayView` draws the
/// selection: it draws only; the pasteboard view under it takes the pointer.
final class LayoutPenOverlayView: NSView {
    private let segments = CAShapeLayer()
    private let rubberBand = CAShapeLayer()
    private let handleLines = CAShapeLayer()
    private let handleDots = CAShapeLayer()
    private let anchors = CAShapeLayer()
    private let closeTarget = CAShapeLayer()
    private(set) var drawing = LayoutPenDrawing()
    override var isFlipped: Bool { true }
    override var isOpaque: Bool { false }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        for layer in [segments, rubberBand, handleLines] { layer.fillColor = nil }
        segments.lineWidth = 1.2
        rubberBand.lineWidth = 1
        rubberBand.lineDashPattern = [4, 3]
        handleLines.lineWidth = 1
        handleDots.lineWidth = 1
        anchors.lineWidth = 1.3
        closeTarget.lineWidth = 1.3
        for layer in [segments, rubberBand, handleLines, handleDots, anchors, closeTarget] {
            self.layer?.addSublayer(layer)
        }
        setAccessibilityElement(false)
    }
    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    func show(_ drawing: LayoutPenDrawing) {
        guard drawing != self.drawing else { return }
        self.drawing = drawing
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let accent = NSColor.controlAccentColor.cgColor
        segments.strokeColor = accent
        rubberBand.strokeColor = accent
        handleLines.strokeColor = accent
        handleDots.fillColor = accent
        handleDots.strokeColor = NSColor.white.cgColor
        anchors.strokeColor = accent
        anchors.fillColor = NSColor.white.cgColor
        closeTarget.strokeColor = accent
        closeTarget.fillColor = accent
        segments.path = drawing.path
        rubberBand.path = drawing.rubberBand
        let lines = CGMutablePath()
        for (a, b) in drawing.handleLines { lines.move(to: a); lines.addLine(to: b) }
        handleLines.path = drawing.handleLines.isEmpty ? nil : lines
        let dots = CGMutablePath()
        for c in drawing.handleDots { dots.addEllipse(in: LayoutPenDrawing.dot(c)) }
        handleDots.path = drawing.handleDots.isEmpty ? nil : dots
        let marks = CGMutablePath()
        for rect in drawing.corners { marks.addRect(rect) }
        for c in drawing.diamonds { marks.addPath(LayoutPenDrawing.diamond(c)) }
        anchors.path = drawing.corners.isEmpty && drawing.diamonds.isEmpty ? nil : marks
        closeTarget.path = drawing.closeTarget.map {
            CGPath(ellipseIn: LayoutPenDrawing.dot($0).insetBy(dx: -1, dy: -1), transform: nil)
        }
        CATransaction.commit()
    }
}

/// The pen overlay in `LayoutPageCanvas`'s stack, over the selection overlay.
@MainActor
struct LayoutPenOverlay: NSViewRepresentable {
    let drawing: LayoutPenDrawing

    func makeNSView(context: Context) -> LayoutPenOverlayView {
        let view = LayoutPenOverlayView(frame: .zero)
        view.show(drawing)
        return view
    }

    func updateNSView(_ view: LayoutPenOverlayView, context: Context) {
        view.show(drawing)
    }
}
