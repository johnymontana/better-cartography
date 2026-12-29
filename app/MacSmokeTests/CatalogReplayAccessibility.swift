// Better Cartography — proprietary, see app/LICENSE.
import AppKit

/// In-process observations of this smoke window only. They cannot verify
/// VoiceOver speech, cursor order or a manual keyboard walkthrough.
@MainActor
enum CatalogReplayAccessibility {
    typealias Observation = (element: (any NSAccessibilityProtocol)?, detail: String)

    static func control(_ label: String, role: NSAccessibility.Role, host: NSView?,
                        in window: NSWindow) async throws -> Observation {
        guard let host, host.window === window, window.isVisible, !host.isHiddenOrHasHiddenAncestor else {
            return (nil, "The control's host was hidden or detached from the smoke window.")
        }
        // SwiftUI publishes virtual accessibility children after layout.
        var result: Observation = (nil, "The window did not finish layout.")
        for attempt in 0..<8 {
            if attempt > 0 { try await Task.sleep(for: .milliseconds(100)) }
            window.contentView?.layoutSubtreeIfNeeded()
            result = inspect(label, role: role, host: host, in: window)
            if result.element != nil { break }
        }
        return result
    }

    /// Some AppKit getters are imported as [NSAccessibilityElement] even
    /// when the backing NSArray contains cell proxies. Iterating the Swift
    /// array traps before a conditional cast can inspect an individual item.
    /// Use the same three no-argument AX getters and keep their ObjC arrays
    /// untyped until the per-child protocol check.
    private static func appendChildren(of node: any NSAccessibilityProtocol,
                                       to queue: inout [any NSAccessibilityProtocol],
                                       seen: inout Set<ObjectIdentifier>) {
        guard let object = node as AnyObject as? any NSObjectProtocol else { return }
        for getter in [#selector(NSAccessibilityProtocol.accessibilityChildren),
                       #selector(NSAccessibilityProtocol.accessibilityChildrenInNavigationOrder),
                       #selector(NSAccessibilityProtocol.accessibilityVisibleChildren)] {
            guard object.responds(to: getter),
                  let children = object.perform(getter)?.takeUnretainedValue() as? NSArray else { continue }
            for index in 0..<children.count {
                guard queue.count < 4097 else { return }
                guard let child = children.object(at: index) as? any NSAccessibilityProtocol,
                      seen.insert(ObjectIdentifier(child as AnyObject)).inserted else { continue }
                queue.append(child)
            }
        }
    }

    /// Start at the actual AX window. Subviews, SwiftUI identifiers and
    /// matching static text are not proof of an accessible control.
    private static func inspect(_ label: String, role: NSAccessibility.Role, host: NSView,
                                in window: NSWindow) -> Observation {
        // Retain the actual proxy objects for this walk. AppKit may otherwise
        // reuse their addresses between siblings. One extra node flags truncation.
        guard let root = window as AnyObject as? any NSAccessibilityProtocol else {
            return (nil, "The smoke window has no accessibility root.")
        }
        var queue: [any NSAccessibilityProtocol] = [root]
        var seen: Set<ObjectIdentifier> = [ObjectIdentifier(window)]
        var index = 0, candidates = 0
        var rejection: String?
        while index < queue.count && index < 4096 {
            let node = queue[index]
            index += 1
            appendChildren(of: node, to: &queue, seen: &seen)
            guard node.accessibilityRole() == role else { continue }
            candidates += 1
            guard node.accessibilityLabel() == label || node.accessibilityTitle() == label else { continue }
            guard node.isAccessibilityElement(), node.isAccessibilityEnabled() else {
                rejection = "The named control was ignored or disabled."
                continue
            }
            guard let content = window.contentView, host.window === window, !host.isHiddenOrHasHiddenAncestor else {
                rejection = "The control's host disappeared."
                continue
            }
            let visible = window.convertToScreen(host.convert(host.visibleRect, to: nil))
                .intersection(node.accessibilityFrame())
            guard visible.width >= 8, visible.height >= 8 else {
                rejection = "The named control had no usable AX frame inside its host."
                continue
            }
            let point = window.convertPoint(fromScreen: NSPoint(x: visible.midX, y: visible.midY))
            let local = content.superview?.convert(point, from: nil) ?? point
            guard let hit = content.hitTest(local), hit === host || hit.isDescendant(of: host) else {
                rejection = "The AX frame was covered or outside its mounted control."
                continue
            }
            return (node, "Enabled \(role.rawValue) “\(label)” in the window AX tree, visible in its host.")
        }
        let limit = index < queue.count ? " Traversal limit reached." : ""
        return (nil, (rejection ?? "No \(role.rawValue) named “\(label)” in \(index) AX nodes (\(candidates) of this role).") + limit)
    }

    /// AppKit reuses the window's field editor. Compare the controls it is
    /// editing, and never count resignation to the window itself as movement.
    private static func focusOwner(in window: NSWindow) -> NSView? {
        guard window.isKeyWindow, let responder = window.firstResponder as? NSView else { return nil }
        let owner: NSView
        if let editor = responder as? NSTextView, editor.isFieldEditor {
            // A SwiftUI text field may install a delegate proxy. Ask the
            // mounted controls which one actually owns the shared editor.
            func editingControl(_ root: NSView) -> NSControl? {
                if let field = root as? NSControl, field.currentEditor() === editor { return field }
                for child in root.subviews where !child.isHidden {
                    if let field = editingControl(child) { return field }
                }
                return nil
            }
            guard let content = window.contentView, let control = editingControl(content) else { return nil }
            owner = control
        } else {
            owner = responder
        }
        guard owner.window === window, owner !== window.contentView,
              !owner.isHiddenOrHasHiddenAncestor, !owner.visibleRect.isEmpty else { return nil }
        return owner
    }

    static func keyLoop(prompt: String, host: NSView?, in window: NSWindow) async throws
        -> (passed: Bool, detail: String) {
        guard window.isKeyWindow else { return (false, "The compact replay window was not the key window.") }
        window.recalculateKeyViewLoop()
        guard let host, let start = focusOwner(in: window), start.isDescendant(of: host),
              (window.firstResponder as? NSTextView)?.string == prompt else {
            let kind = window.firstResponder.map { String(describing: type(of: $0)) } ?? "none"
            return (false, "Could not confirm initial focus in the populated search field. First responder was \(kind).")
        }
        window.selectNextKeyView(nil)
        try await Task.sleep(for: .milliseconds(200))
        let next = focusOwner(in: window)
        window.selectPreviousKeyView(nil)
        try await Task.sleep(for: .milliseconds(200))
        guard let next else { return (false, "Next key view did not land on a visible control in this window.") }
        guard next !== start else { return (false, "Next key view stayed on the Catalog search field.") }
        guard focusOwner(in: window) === start else {
            return (false, "Previous key view did not return from \(type(of: next)) to search.")
        }
        return (true, "AppKit moved from search to \(type(of: next)) and back to search.")
    }
}
