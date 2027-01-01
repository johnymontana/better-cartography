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
    /// Keep the ObjC arrays untyped. A proxy can answer the child getters
    /// without declaring NSAccessibilityProtocol itself.
    private static func appendChildren(of node: AnyObject, to queue: inout [AnyObject],
                                       seen: inout Set<ObjectIdentifier>) {
        guard let object = node as? any NSObjectProtocol else { return }
        for getter in [#selector(NSAccessibilityProtocol.accessibilityChildren),
                       #selector(NSAccessibilityProtocol.accessibilityChildrenInNavigationOrder),
                       #selector(NSAccessibilityProtocol.accessibilityVisibleChildren)] {
            guard object.responds(to: getter),
                  let children = object.perform(getter)?.takeUnretainedValue() as? NSArray else { continue }
            for index in 0..<children.count {
                guard queue.count < 4097 else { return }
                let child = children.object(at: index) as AnyObject
                guard seen.insert(ObjectIdentifier(child)).inserted else { continue }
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
        var queue: [AnyObject] = [root as AnyObject]
        var seen: Set<ObjectIdentifier> = [ObjectIdentifier(window)]
        var index = 0, candidates = 0
        var untyped = 0, addedByUntyped = 0
        var rejection: String?
        func counts() -> String {
            "Visited \(index) AX nodes (\(candidates) of this role). " +
            "Nodes without NSAccessibilityProtocol (\(untyped)) added \(addedByUntyped) unique children."
        }
        while index < queue.count && index < 4096 {
            let object = queue[index]
            index += 1
            let previousCount = queue.count
            appendChildren(of: object, to: &queue, seen: &seen)
            // Only a protocol-conforming control can supply the observation.
            guard let node = object as? any NSAccessibilityProtocol else {
                untyped += 1
                addedByUntyped += queue.count - previousCount
                continue
            }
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
            return (node, "Enabled \(role.rawValue) “\(label)” in the window AX tree, visible in its host. \(counts())")
        }
        let limit = index < queue.count ? " Traversal limit reached." : ""
        let reason = rejection ?? "No \(role.rawValue) named “\(label)”."
        return (nil, "\(reason) \(counts())\(limit)")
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

    static func keyLoop(prompt: String, host: NSView?, in window: NSWindow,
                        proposalIntact: @MainActor () -> Bool) async throws
        -> (passed: Bool, detail: String) {
        guard window.isKeyWindow else { return (false, "The compact replay window was not the key window.") }
        guard let host, let start = focusOwner(in: window), start.isDescendant(of: host),
              (window.firstResponder as? NSTextView)?.string == prompt else {
            let kind = window.firstResponder.map { String(describing: type(of: $0)) } ?? "none"
            return (false, "Could not confirm initial focus in the populated search field. First responder was \(kind).")
        }
        guard proposalIntact() else { return (false, "The search, selection or plan changed before Tab.") }

        // Give the active editor and SwiftUI the actual key sequence. Do not
        // rebuild the key loop, move focus directly or post events globally.
        func sendTab(backwards: Bool) -> String? {
            let key = backwards ? "Shift-Tab" : "Tab"
            let character = backwards ? "\u{19}" : "\t"
            for phase in [NSEvent.EventType.keyDown, .keyUp] {
                guard window.isKeyWindow, window.isVisible, window.attachedSheet == nil else {
                    return "\(key) stopped because the smoke window lost focus or presented a sheet."
                }
                guard (window.firstResponder as? NSTextView)?.hasMarkedText() != true else {
                    return "\(key) stopped during text composition."
                }
                guard let event = NSEvent.keyEvent(
                    with: phase, location: .zero, modifierFlags: backwards ? .shift : [],
                    timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                    context: nil, characters: character, charactersIgnoringModifiers: character,
                    isARepeat: false, keyCode: 48) else { return "Could not construct \(key) for the smoke window." }
                window.sendEvent(event)
            }
            return nil
        }

        if let reason = sendTab(backwards: false) { return (false, reason) }
        try await Task.sleep(for: .milliseconds(200))
        guard proposalIntact() else { return (false, "Tab changed the search, selection or plan.") }
        guard let next = focusOwner(in: window) else {
            return (false, "Tab did not land on a visible control in the smoke window.")
        }
        guard next !== start else {
            let access = NSApp.isFullKeyboardAccessEnabled ? "on" : "off"
            return (false, "Tab stayed on the Catalog search field. Full keyboard access was \(access).")
        }
        let destination = next.isDescendant(of: host) ? "in the Catalog pane" : "elsewhere in the window"
        if let reason = sendTab(backwards: true) { return (false, reason) }
        try await Task.sleep(for: .milliseconds(200))
        guard proposalIntact() else { return (false, "Shift-Tab changed the search, selection or plan.") }
        guard focusOwner(in: window) === start, (window.firstResponder as? NSTextView)?.string == prompt else {
            return (false, "Shift-Tab did not return from \(type(of: next)) to the populated search field.")
        }
        return (true, "Tab moved from search to \(type(of: next)) \(destination). " +
                "Shift-Tab returned to search with the same selection and plan.")
    }
}
