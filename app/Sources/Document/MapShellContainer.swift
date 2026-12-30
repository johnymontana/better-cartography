// Better Cartography — proprietary, see app/LICENSE.
import AppKit

/// Keeps the real split shell and an optional compact panel in one AppKit tree.
/// Moving a panel changes its superview, never its controller or SwiftUI root.
@MainActor
final class MapShellContainer: NSViewController {
    let split = MapShellSplitViewController()
    let parking = NSView()
    let overlay = NSVisualEffectView()
    let overlayBody = NSView()
    private let heading = NSTextField(labelWithString: "")
    private let message = NSTextField(wrappingLabelWithString: "")
    private let status = NSVisualEffectView()
    private let close = NSButton()
    var onLayout: (() -> Void)?
    var onCloseOverlay: (() -> Void)?
    var overlaySide: MapShellOverlay?
    var overlayWidth: CGFloat = 310

    override func loadView() {
        let root = MapShellRootView()
        root.onLayout = { [weak self] in self?.layoutShell() }
        view = root
        addChild(split); root.addSubview(split.view)
        parking.isHidden = true; root.addSubview(parking)
        overlay.material = .sidebar; overlay.blendingMode = .withinWindow
        overlay.wantsLayer = true; overlay.layer?.cornerRadius = 12
        overlay.layer?.borderWidth = 1
        overlay.layer?.borderColor = NSColor.separatorColor.cgColor
        overlay.isHidden = true
        overlay.setAccessibilityRole(.group)
        heading.font = .preferredFont(forTextStyle: .headline)
        close.bezelStyle = .inline
        close.image = NSImage(systemSymbolName: "xmark", accessibilityDescription: "Close panel")
        close.setAccessibilityLabel("Close panel")
        close.target = self; close.action = #selector(closeOverlay(_:))
        overlay.addSubview(heading); overlay.addSubview(close); overlay.addSubview(overlayBody)
        root.addSubview(overlay)
        status.material = .headerView
        status.blendingMode = .withinWindow
        status.isHidden = true
        message.font = .preferredFont(forTextStyle: .callout)
        message.textColor = .labelColor
        status.addSubview(message)
        root.addSubview(status)
    }
    private func layoutShell() {
        let textWidth = max(0, view.bounds.width - 24)
        let size = NSSize(width: textWidth, height: .greatestFiniteMagnitude)
        let height: CGFloat = status.isHidden ? 0 : max(32, (message.cell?.cellSize(forBounds:
            NSRect(origin: .zero, size: size)).height ?? 20) + 12)
        let body = view.bounds.divided(atDistance: height, from: .minYEdge)
        status.frame = body.slice
        message.frame = NSRect(x: 12, y: 6, width: textWidth, height: max(0, height - 12))
        split.view.frame = body.remainder
        parking.frame = body.remainder
        let width = min(overlayWidth, max(0, view.bounds.width - 24))
        let x: CGFloat = overlaySide == .layers ? 12 : view.bounds.maxX - width - 12
        overlay.frame = NSRect(x: x, y: height + 12, width: width, height: max(0, body.remainder.height - 24))
        heading.frame = NSRect(x: 12, y: overlay.bounds.height - 32, width: max(0, width - 54), height: 20)
        close.frame = NSRect(x: width - 32, y: overlay.bounds.height - 32, width: 20, height: 20)
        overlayBody.frame = NSRect(x: 0, y: 0, width: width, height: max(0, overlay.bounds.height - 42))
        onLayout?()
    }
    func showOverlay(_ side: MapShellOverlay?, width: CGFloat, pages: Bool = false) {
        let title = side == .layers ? (pages ? "Pages and Items" : "Layers") : "Inspector"
        guard overlaySide != side || overlayWidth != width || heading.stringValue != title else { return }
        overlaySide = side; overlayWidth = width
        heading.stringValue = title
        overlay.setAccessibilityLabel(heading.stringValue)
        overlay.isHidden = side == nil
        view.needsLayout = true
    }
    func showRefusal(_ text: String?) {
        guard message.stringValue != text ?? "" else { return }
        message.stringValue = text ?? ""
        status.isHidden = text == nil
        view.needsLayout = true
        if let text { NSAccessibility.post(element: message, notification: .announcementRequested,
            userInfo: [.announcement: text, .priority: NSAccessibilityPriorityLevel.medium.rawValue]) }
    }
    @objc private func closeOverlay(_ sender: Any?) { onCloseOverlay?() }
}

/// Native divider admission must query the current owner synchronously: the
/// first raw keystroke can precede the shell's observed layout update.
@MainActor final class MapShellSplitViewController: NSSplitViewController {
    var canCollapsePanel: ((NSView) -> Bool)?
    override func splitView(_ splitView: NSSplitView, canCollapseSubview subview: NSView) -> Bool {
        let nativeAllows = super.splitView(splitView, canCollapseSubview: subview)
        return nativeAllows && (canCollapsePanel?(subview) ?? true)
    }
}

@MainActor private final class MapShellRootView: NSView {
    var onLayout: (() -> Void)?
    override func layout() { super.layout(); onLayout?() }
}
