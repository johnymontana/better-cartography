// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import ScreenCaptureKit
import XCTest

@MainActor
enum StudioWindowCapture {
    /// Current-process only. Unlike cacheDisplay, the composited window
    /// includes the native selected segment, glass and the Metal surface.
    static func capture(_ window: NSWindow) async throws -> NSBitmapImageRep {
        window.displayIfNeeded()
        let own = try await SCShareableContent.currentProcess
        let target = try XCTUnwrap(own.windows.first { Int($0.windowID) == window.windowNumber })
        let filter = SCContentFilter(desktopIndependentWindow: target)
        let config = SCStreamConfiguration()
        config.width = Int(window.frame.width * window.backingScaleFactor)
        config.height = Int(window.frame.height * window.backingScaleFactor)
        config.showsCursor = false
        config.ignoreShadowsSingleWindow = true
        let image: CGImage
        do {
            image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        } catch let error as SCStreamError where error.code == .internalError {
            // The compositor can fail to start just after activation. Keep
            // exactly the same window filter and propagate any second error.
            print("Retrying sample capture after ScreenCaptureKit failed to start (\(error.code.rawValue)).")
            try await Task.sleep(for: .milliseconds(500))
            image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        }
        return NSBitmapImageRep(cgImage: image)
    }
}
