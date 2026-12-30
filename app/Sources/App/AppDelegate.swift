// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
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
    }

    func applicationWillTerminate(_ notification: Notification) {
        retention?.cancel()
    }

    func applicationShouldOpenUntitledFile(_ sender: NSApplication) -> Bool {
        guard WelcomeLaunchPolicy.shouldPresentAutomatically() else { return true }
        showWelcome(nil)
        return false
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        guard !flag, NSDocumentController.shared.documents.isEmpty,
              WelcomeLaunchPolicy.shouldPresentAutomatically() else { return true }
        showWelcome(nil)
        return false
    }

    func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool { true }

    // MARK: - Settings (#691)

    @MainActor private var settingsWindow: AgentChatSettingsWindowController?

    /// Better Cartography › Settings… (⌘,).
    @MainActor @IBAction func showSettings(_ sender: Any?) {
        let controller = settingsWindow ?? AgentChatSettingsWindowController()
        settingsWindow = controller
        controller.present()
    }

    private var studioHelpWindow: NSWindowController?

    @MainActor @IBAction func showStudioHelp(_ sender: Any?) {
        let editor = NSApp.mainWindow?.windowController as? MapWindowController
        let mode = editor?.studio.mode ?? .workbench
        let controller: NSWindowController
        if let existing = studioHelpWindow {
            controller = existing
        } else {
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 510, height: 625),
                                  styleMask: [.titled, .closable, .resizable, .miniaturizable],
                                  backing: .buffered, defer: true)
            window.title = "Better Cartography Help"
            window.isRestorable = false
            window.isReleasedWhenClosed = false
            window.center()
            controller = NSWindowController(window: window)
            studioHelpWindow = controller
        }
        let content = StudioHelp(mode: mode) { [weak self] in self?.showWelcome(nil) }
        let host = NSHostingController(rootView: content)
        host.sizingOptions = [.minSize]
        if let window = controller.window {
            let frame = window.frame
            window.contentViewController = host
            window.contentMinSize = NSSize(width: 360, height: 300)
            window.setFrame(frame, display: true)
        }
        controller.showWindow(nil)
    }

    @MainActor @IBAction func showStudioAbout(_ sender: Any?) {
        let credits = NSAttributedString(string: "Native cartography for macOS\nWorkbench · Drawing Board · Proof Room\n\nTetons sample from USGS public domain data",
                                         attributes: [.font: NSFont.systemFont(ofSize: NSFont.smallSystemFontSize),
                                                      .foregroundColor: NSColor.secondaryLabelColor])
        NSApp.orderFrontStandardAboutPanel(options: [.credits: credits])
    }

    // MARK: - Welcome (#76)

    @MainActor private var welcomeWindow: WelcomeWindowController?

    /// Window › Welcome: repeat the sample/manual-first choice at any time.
    @MainActor @IBAction func showWelcome(_ sender: Any?) {
        if let welcomeWindow { welcomeWindow.present(); return }
        let controller = WelcomeWindowController(loadSample: { [weak self] in
            guard let self else { throw CancellationError() }
            try await self.openBundledSample()
        }, createMap: { [weak self] in
            NSDocumentController.shared.newDocument(nil)
            self?.welcomeWindow?.close()
        }, chooseMap: {
            // Keep Welcome available when the user cancels the Open panel.
            NSDocumentController.shared.openDocument(nil)
        }, chooseModels: { [weak self] in self?.showModels(nil) })
        welcomeWindow = controller
        controller.present()
    }

    /// Sample preparation owns no visible document until the loader succeeds.
    @MainActor private func openBundledSample() async throws {
        let document = try await BundledSampleLoader.makeDocument()
        do { try Task.checkCancellation() }
        catch { document.close(); throw error }
        NSDocumentController.shared.addDocument(document)
        document.makeWindowControllers()
        // The explicit Welcome action hands keyboard focus to its new map,
        // including when invoked through native accessibility from the background.
        NSApp.activate()
        document.showWindows()
        document.windowControllers.first?.window?.makeKeyAndOrderFront(nil)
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
}
