// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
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

    /// Applies the conversation-history retention to every map at launch and daily
    /// while the app runs (#324), off the main actor.
    private var retention: Task<Void, Never>?

    func applicationDidFinishLaunching(_ notification: Notification) {
        retention = ConversationService.app.scheduleRetention()
        showModelsIfFirstRun()
    }

    func applicationWillTerminate(_ notification: Notification) {
        retention?.cancel()
    }

    func applicationShouldOpenUntitledFile(_ sender: NSApplication) -> Bool { true }

    func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool { true }

    // MARK: - Settings (#691)

    @MainActor private var settingsWindow: AgentChatSettingsWindowController?

    /// Better Cartography › Settings… (⌘,).
    @MainActor @IBAction func showSettings(_ sender: Any?) {
        let controller = settingsWindow ?? AgentChatSettingsWindowController()
        settingsWindow = controller
        controller.present()
    }

    // MARK: - Models (#503)

    /// The one Models window, made on first use.
    @MainActor private var modelsWindow: ModelManagerWindowController?

    /// Better Cartography › Models…
    @MainActor @IBAction func showModels(_ sender: Any?) {
        let controller = modelsWindow ?? ModelManagerWindowController()
        modelsWindow = controller
        controller.present()
    }

    /// The first launch with no recorded model choice opens the Models window with its
    /// first-run question. It never blocks: maps open and work as usual beside it.
    @MainActor private func showModelsIfFirstRun() {
        guard ModelManagerWindowController.isFirstRun() else { return }
        showModels(nil)
    }
}
