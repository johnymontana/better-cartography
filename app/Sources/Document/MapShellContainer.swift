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
    private let close = MapShellCloseButton()
    var onLayout: (() -> Void)?
    var onCloseOverlay: (() -> Void)?
    var onBeforeCloseOverlay: (() -> Void)?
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
        close.beforeChange = { [weak self] in self?.onBeforeCloseOverlay?() }
        overlay.addSubview(heading); overlay.addSubview(close); overlay.addSubview(overlayBody)
        root.addSubview(overlay)
        message.font = .preferredFont(forTextStyle: .caption1)
        message.textColor = .secondaryLabelColor; message.isHidden = true
        root.addSubview(message)
    }
    private func layoutShell() {
        split.view.frame = view.bounds
        parking.frame = view.bounds
        let width = min(overlayWidth, max(0, view.bounds.width - 24))
        let x: CGFloat = overlaySide == .layers ? 12 : view.bounds.maxX - width - 12
        overlay.frame = NSRect(x: x, y: 12, width: width, height: max(0, view.bounds.height - 24))
        heading.frame = NSRect(x: 12, y: overlay.bounds.height - 32, width: max(0, width - 54), height: 20)
        close.frame = NSRect(x: width - 32, y: overlay.bounds.height - 32, width: 20, height: 20)
        overlayBody.frame = NSRect(x: 0, y: 0, width: width, height: max(0, overlay.bounds.height - 42))
        message.frame = NSRect(x: 12, y: 4, width: max(0, view.bounds.width - 24), height: 24)
        onLayout?()
    }
    func showOverlay(_ side: MapShellOverlay?, width: CGFloat) {
        guard overlaySide != side || overlayWidth != width else { return }
        overlaySide = side; overlayWidth = width
        heading.stringValue = side == .layers ? "Layers" : "Inspector"
        overlay.setAccessibilityLabel(heading.stringValue)
        overlay.isHidden = side == nil
        view.needsLayout = true
    }
    func showRefusal(_ text: String?) {
        message.stringValue = text ?? ""; message.isHidden = text == nil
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

@MainActor private final class MapShellCloseButton: NSButton {
    var beforeChange: (() -> Void)?
    override func mouseDown(with event: NSEvent) { beforeChange?(); super.mouseDown(with: event) }
}
