// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine

final class AppDelegate: NSObject, NSApplicationDelegate {
    // Retain the resource capability through the real app entry point, so
    // release dead stripping cannot discard terrain's embedded Metal library.
    // This reads build metadata only; it does not create a Metal device.
    private(set) var terrainKernelInfo: TerrainExecutorKernelInfo?

    func applicationWillFinishLaunching(_ notification: Notification) {
        terrainKernelInfo = terrainExecutorKernelInfo()
        NSApp.mainMenu = MainMenu.build()
    }

    func applicationShouldOpenUntitledFile(_ sender: NSApplication) -> Bool { true }

    func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool { true }
}
