// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import QuartzCore

/// A transparent, event-transparent layer over the Metal canvas. Only the
/// selected label's quad, anchor and rotation handle are drawn here.
final class LabelOverlayView: NSView {
    var onBounds: ((CGRect?) -> Void)?
    private let outline = CAShapeLayer()
    private let connector = CAShapeLayer()
    private let handles = CAShapeLayer()
    override var isFlipped: Bool { true }
    override var isOpaque: Bool { false }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        outline.fillColor = nil
        outline.lineDashPattern = [4, 3]
        outline.lineWidth = 1.5
        connector.fillColor = nil
        connector.lineWidth = 1
        handles.lineWidth = 1.5
        layer?.addSublayer(outline)
        layer?.addSublayer(connector)
        layer?.addSublayer(handles)
        setAccessibilityElement(false)
    }
    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    func show(quad: [CGPoint], anchor: CGPoint, locked: Bool) {
        guard quad.count == 4, let first = quad.first, let handle = LabelGeometry.handle(quad: quad) else {
            clear()
            return
        }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let color = (locked ? NSColor.secondaryLabelColor : NSColor.controlAccentColor).cgColor
        outline.strokeColor = color
        connector.strokeColor = color
        handles.strokeColor = color
        handles.fillColor = NSColor.windowBackgroundColor.cgColor
        let box = CGMutablePath()
        box.move(to: first)
        for point in quad.dropFirst() { box.addLine(to: point) }
        box.closeSubpath()
        outline.path = box
        let line = CGMutablePath()
        line.move(to: CGPoint(x: (quad[0].x + quad[1].x) / 2, y: (quad[0].y + quad[1].y) / 2))
        line.addLine(to: handle)
        connector.path = line
        let dots = CGMutablePath()
        dots.addEllipse(in: CGRect(x: anchor.x - 3, y: anchor.y - 3, width: 6, height: 6))
        if !locked { dots.addEllipse(in: CGRect(x: handle.x - 5, y: handle.y - 5, width: 10, height: 10)) }
        handles.path = dots
        onBounds?(box.boundingBoxOfPath.union(dots.boundingBoxOfPath))
        connector.isHidden = locked
        CATransaction.commit()
    }

    func clear() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        outline.path = nil
        connector.path = nil
        handles.path = nil
        onBounds?(nil)
        CATransaction.commit()
    }
}
