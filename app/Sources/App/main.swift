// Better Cartography — proprietary, see app/LICENSE.
//
// Explicit entry point. `@main` on an NSApplicationDelegate only calls
// NSApplicationMain, which instantiates the delegate from a main nib; this
// app has no nib, so the delegate must be created and installed here.
import AppKit
import CartoEngine
#if DEBUG
import CartoAgent
#endif

let application = NSApplication.shared

// The packager sets this flag. A broken packaged app must fail visibly rather
// than silently consulting Homebrew or downloading an extension at first use.
if Bundle.main.object(forInfoDictionaryKey: "CartoBundledRuntime") as? Bool == true {
    do {
        guard let resources = Bundle.main.resourceURL else {
            throw NSError(domain: "BetterCartography.Runtime", code: 1,
                          userInfo: [NSLocalizedDescriptionKey: "The app bundle has no Resources directory."])
        }
        try initializeBundledRuntime(resourceDirectory: resources.path)
    } catch {
        let message = if case let EngineError.Failed(text) = error { text } else { error.localizedDescription }
        let alert = NSAlert()
        alert.alertStyle = .critical
        alert.messageText = "Better Cartography could not start"
        alert.informativeText = "The app’s bundled runtime is missing or incompatible. Re-download and reinstall the complete app.\n\n\(message)"
        alert.addButton(withTitle: "Quit")
        alert.runModal()
        exit(EXIT_FAILURE)
    }
}

do {
    try AgentResources.startupCoordinator().installNativeResources()
} catch {
    NSLog("Local rendering resources failed to initialize: %@", String(describing: error))
    let alert = NSAlert()
    alert.alertStyle = .critical
    alert.messageText = "Better Cartography could not start"
    alert.informativeText = "Local rendering resources could not be initialized. Quit and reopen the app."
    #if DEBUG
    if let fixtureError = error as? DebugResourceProfileFixture.FixtureError {
        alert.informativeText = fixtureError.localizedDescription
    } else if let fixtureError = error as? DebugAgentQARoot.FixtureError {
        alert.informativeText = fixtureError.localizedDescription
    }
    #endif
    alert.addButton(withTitle: "Quit")
    alert.runModal()
    exit(EXIT_FAILURE)
}

#if DEBUG
// An invalid catalog fixture argument (#336) fails before documents open.
if case .failure(let error) = DebugCatalogFixture.current {
    let alert = NSAlert()
    alert.alertStyle = .critical
    alert.messageText = "Better Cartography could not start"
    alert.informativeText = error.localizedDescription
    alert.addButton(withTitle: "Quit")
    alert.runModal()
    exit(EXIT_FAILURE)
}
#endif

let appDelegate = AppDelegate()
application.delegate = appDelegate
exit(NSApplicationMain(CommandLine.argc, CommandLine.unsafeArgv))
