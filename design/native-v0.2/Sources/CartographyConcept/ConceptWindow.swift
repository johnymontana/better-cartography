import AppKit
import SwiftUI

/// Observe the actual native frame, including toolbar/titlebar; SwiftUI's defaultSize
/// specifies content size and would otherwise make an 800×500 capture too tall.
struct ConceptWindow: NSViewRepresentable {
    let requestedSize: CGSize?
    let onResize: (CGSize) -> Void

    func makeNSView(context: Context) -> ObserverView {
        let view = ObserverView()
        view.requestedSize = requestedSize
        view.onResize = onResize
        return view
    }

    func updateNSView(_ view: ObserverView, context: Context) { view.onResize = onResize }

    final class ObserverView: NSView {
        var requestedSize: CGSize?
        var onResize: ((CGSize) -> Void)?
        private var observed: NSWindow?
        private var resizeObserver: NSObjectProtocol?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let window, observed !== window else { return }
            if let resizeObserver { NotificationCenter.default.removeObserver(resizeObserver) }
            observed = window
            window.minSize = NSSize(width: ConceptLayout.minimumWindowWidth, height: ConceptLayout.minimumWindowHeight)
            if let requestedSize {
                var frame = window.frame
                frame.size = requestedSize
                window.setFrame(frame, display: false)
                window.center()
            }
            resizeObserver = NotificationCenter.default.addObserver(forName: NSWindow.didResizeNotification,
                                                                     object: window, queue: .main) { [weak self] _ in
                self?.report()
            }
            // Publish after SwiftUI's current view update has completed.
            DispatchQueue.main.async { [weak self] in self?.report() }
        }

        private func report() {
            if let size = window?.frame.size { onResize?(size) }
        }

        deinit {
            if let resizeObserver { NotificationCenter.default.removeObserver(resizeObserver) }
        }
    }
}
