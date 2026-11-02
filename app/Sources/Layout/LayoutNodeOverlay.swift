// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import QuartzCore
import SwiftUI

/// What the node overlay draws of the path the anchor tool edits (#861),
/// in view points (y down): its outline (the drag's preview while one
/// runs), each node's anchor as board 07's legend has them (a square for a
/// corner, a circle for a smooth node, a diamond for a symmetric one; the
/// selected ones filled), and the selected nodes' handle lines and handle
/// dots. Pure, so tests read it without a window.
struct LayoutNodeDrawing: Equatable {
    var outline: CGPath?
    /// Optional source geometry and frame boundary for live GIS features (#904).
    var sourceOutline: CGPath?
    var clipPath: CGPath?
    var ancestorClips: [RepresentationAnchorClip] = []
    var corners: [CGPoint] = []
    var circles: [CGPoint] = []
    var diamonds: [CGPoint] = []
    /// The selected anchors, filled.
    var selected: [CGPoint] = []
    var handleLines: [(CGPoint, CGPoint)] = []
    var handleDots: [CGPoint] = []

    static let anchorSize = 8.0

    static func == (a: LayoutNodeDrawing, b: LayoutNodeDrawing) -> Bool {
        a.outline == b.outline && a.sourceOutline == b.sourceOutline && a.clipPath == b.clipPath && a.ancestorClips == b.ancestorClips && a.corners == b.corners && a.circles == b.circles && a.diamonds == b.diamonds
            && a.selected == b.selected && a.handleDots == b.handleDots
            && a.handleLines.elementsEqual(b.handleLines, by: { $0.0 == $1.0 && $0.1 == $1.1 })
    }

    var isEmpty: Bool { outline == nil && corners.isEmpty && circles.isEmpty && diamonds.isEmpty }

    static func make(path: LayoutAnchorPath, selected: Set<UInt32>, geometry g: LayoutPageGeometry) -> LayoutNodeDrawing {
        var drawing = LayoutNodeDrawing()
        let outline = CGMutablePath()
        for s in path.closed.indices {
            let run = path.subpath(s)
            guard let first = run.first else { continue }
            outline.move(to: g.viewPoint(first.p))
            var pairs = Array(zip(run, run.dropFirst()))
            if path.closed[s], run.count > 1, let last = run.last { pairs.append((last, first)) }
            for (a, b) in pairs {
                if a.outHandle == nil, b.inHandle == nil {
                    outline.addLine(to: g.viewPoint(b.p))
                } else {
                    outline.addCurve(to: g.viewPoint(b.p), control1: g.viewPoint(a.outHandle ?? a.p),
                                     control2: g.viewPoint(b.inHandle ?? b.p))
                }
            }
            if path.closed[s] { outline.closeSubpath() }
        }
        drawing.outline = path.nodes.isEmpty ? nil : outline
        for node in path.nodes {
            let v = g.viewPoint(node.p)
            switch node.mode {
            case .corner: drawing.corners.append(v)
            case .smooth: drawing.circles.append(v)
            case .symmetric: drawing.diamonds.append(v)
            }
            guard selected.contains(node.id) else { continue }
            drawing.selected.append(v)
            for h in [node.inHandle, node.outHandle].compactMap({ $0 }) {
                let hv = g.viewPoint(h)
                drawing.handleLines.append((v, hv))
                drawing.handleDots.append(hv)
            }
        }
        return drawing
    }

    /// The mark of an anchor of `mode` at `c`.
    static func mark(_ c: CGPoint, mode: LayoutNodeMode) -> CGPath {
        let r = anchorSize / 2
        switch mode {
        case .corner:
            return CGPath(rect: CGRect(x: Double(c.x) - r, y: Double(c.y) - r, width: anchorSize, height: anchorSize),
                          transform: nil)
        case .smooth:
            return CGPath(ellipseIn: CGRect(x: Double(c.x) - r, y: Double(c.y) - r, width: anchorSize, height: anchorSize),
                          transform: nil)
        case .symmetric:
            return LayoutPenDrawing.diamond(c)
        }
    }
}

/// A transparent, event-transparent layer over the Layout canvas that draws
/// the anchor tool's path (#861), as `LayoutPenOverlayView` draws the pen's
/// draft: it draws only; the pasteboard view under it takes the pointer.
final class LayoutNodeOverlayView: NSView {
    private let outline = CAShapeLayer()
    private let source = CAShapeLayer()
    private var clipMasks: [CAShapeLayer] = []
    private let handleLines = CAShapeLayer()
    private let handleDots = CAShapeLayer()
    private let anchors = CAShapeLayer()
    private let selected = CAShapeLayer()
    private(set) var drawing = LayoutNodeDrawing()
    override var isFlipped: Bool { true }
    override var isOpaque: Bool { false }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        outline.fillColor = nil
        handleLines.fillColor = nil
        outline.lineWidth = 1.2
        handleLines.lineWidth = 1
        handleDots.lineWidth = 1
        anchors.lineWidth = 1.3
        selected.lineWidth = 1.3
        source.fillColor = nil
        source.lineWidth = 1.6
        source.lineDashPattern = [5, 4]
        for layer in [outline, source, handleLines, handleDots, anchors, selected] { self.layer?.addSublayer(layer) }
        setAccessibilityElement(false)
    }
    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override func layout() {
        super.layout()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for mask in clipMasks { mask.frame = bounds }
        CATransaction.commit()
    }

    func show(_ drawing: LayoutNodeDrawing) {
        guard drawing != self.drawing else { return }
        self.drawing = drawing
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let accent = NSColor.controlAccentColor.cgColor
        outline.strokeColor = accent
        handleLines.strokeColor = accent
        handleDots.fillColor = accent
        handleDots.strokeColor = NSColor.white.cgColor
        anchors.strokeColor = accent
        anchors.fillColor = NSColor.white.cgColor
        selected.strokeColor = accent
        selected.fillColor = accent
        outline.path = drawing.outline
        source.strokeColor = NSColor(srgbRed: 0.80, green: 0.04, blue: 0.64, alpha: 1).cgColor
        source.path = drawing.sourceOutline
        let clips = (drawing.clipPath.map { [RepresentationAnchorClip(path: $0)] } ?? []) + drawing.ancestorClips
        // A mask on each mask intersects all boundaries without flattening
        // curves or losing an ancestor's even-odd holes.
        if clips.count != clipMasks.count {
            layer?.mask = nil
            clipMasks = clips.map { _ in CAShapeLayer() }
            for (parent, child) in zip(clipMasks, clipMasks.dropFirst()) { parent.mask = child }
            layer?.mask = clipMasks.first
        }
        for (mask, clip) in zip(clipMasks, clips) {
            mask.frame = bounds
            mask.path = clip.path
            mask.fillRule = clip.evenOdd ? .evenOdd : .nonZero
        }
        let lines = CGMutablePath()
        for (a, b) in drawing.handleLines { lines.move(to: a); lines.addLine(to: b) }
        handleLines.path = drawing.handleLines.isEmpty ? nil : lines
        let dots = CGMutablePath()
        for c in drawing.handleDots { dots.addEllipse(in: LayoutPenDrawing.dot(c)) }
        handleDots.path = drawing.handleDots.isEmpty ? nil : dots
        let marks = CGMutablePath(), filled = CGMutablePath()
        let modes: [(LayoutNodeMode, [CGPoint])] = [(.corner, drawing.corners), (.smooth, drawing.circles),
                                                     (.symmetric, drawing.diamonds)]
        for (mode, points) in modes {
            for c in points {
                let mark = LayoutNodeDrawing.mark(c, mode: mode)
                if drawing.selected.contains(c) { filled.addPath(mark) } else { marks.addPath(mark) }
            }
        }
        anchors.path = marks.isEmpty ? nil : marks
        selected.path = filled.isEmpty ? nil : filled
        CATransaction.commit()
    }
}

/// The node overlay in `LayoutPageCanvas`'s stack, over the pen overlay.
@MainActor
struct LayoutNodeOverlay: NSViewRepresentable {
    let drawing: LayoutNodeDrawing

    func makeNSView(context: Context) -> LayoutNodeOverlayView {
        let view = LayoutNodeOverlayView(frame: .zero)
        view.show(drawing)
        return view
    }

    func updateNSView(_ view: LayoutNodeOverlayView, context: Context) {
        view.show(drawing)
    }
}
