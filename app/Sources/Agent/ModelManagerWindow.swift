// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI

/// The app-level Models window (#503): one per process, not per map, opened from
/// Better Cartography › Models… and at the first launch with no recorded model choice.
@MainActor
final class ModelManagerWindowController: NSWindowController, NSWindowDelegate {
    static let identifier = NSUserInterfaceItemIdentifier("ModelManager")

    let model: ModelManagerModel
    /// Strong: the window's backend lives as long as the window controller, so running
    /// installs keep their handles while the window is closed.
    private let backend: any ModelManagerBackend

    init() {
        let backend: any ModelManagerBackend
        let controller: ModelManagerController?
        do {
            // The process's one model manager (AgentResources unloads through the
            // coordinator, so deleting an active model cancels its generations first).
            let management = try AgentResources.modelManagement()
            let made = ModelManagerController(management: management, store: AgentResources.modelStore,
                                              coordinator: AgentResources.coordinator)
            backend = made
            controller = made
        } catch {
            backend = UnavailableModelManagerBackend(error: error)
            controller = nil
        }
        self.backend = backend
        model = ModelManagerModel(backend: backend)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 980, height: 600),
                              styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: true)
        window.title = "Models"
        window.identifier = Self.identifier
        window.isRestorable = false
        window.setFrameAutosaveName("ModelManager")
        super.init(window: window)
        window.delegate = self
        if let controller {
            controller.window = window
            controller.model = model
            window.contentViewController = NSHostingController(rootView: ModelManagerSheet(model: model, controller: controller))
        } else {
            window.contentViewController = NSHostingController(rootView: UnavailableModelsView(model: model))
        }
        window.center()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    /// Show the window and read the store again.
    func present() {
        showWindow(nil)
        model.reload()
    }
}

/// When the shipped catalog cannot be read: the window says so; maps are unaffected.
@MainActor
final class UnavailableModelManagerBackend: ModelManagerBackend {
    let error: any Error
    init(error: any Error) { self.error = error }

    func load() async throws -> ModelManagerSnapshot { throw error }
    func install(entryID: String) throws -> AsyncStream<InstallProgressEvent> { throw error }
    func importBundle(at: URL, entryID: String) throws -> AsyncStream<InstallProgressEvent> { throw error }
    func cancel(entryID: String) {}
    func verify(entryID: String) async throws -> VerifiedTimings { throw error }
    func deletionImpact(entryID: String) async throws -> DeletionImpact { throw error }
    func remove(entryID: String, impact: DeletionImpact) async throws { throw error }
    func setProfile(id: String) async throws { throw error }
    func measure(entryID: String) async throws -> VerifiedTimings { throw error }
    func recordSetupChoice(_ choice: SetupChoice) throws { throw error }
}

private struct UnavailableModelsView: View {
    let model: ModelManagerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Local Models").font(.headline)
            Label(model.unavailable ?? "Reading the model catalog…", systemImage: "exclamationmark.triangle")
            Spacer()
        }
        .padding(20)
        .frame(minWidth: 520, minHeight: 200, alignment: .topLeading)
    }
}

extension ModelManagerWindowController {
    /// First launch: no recorded model choice (`setup.json` absent). Not for the debug
    /// probe's automated launches (`-AgentProbe`), nor with `-ModelSetupPrompt NO`.
    static func isFirstRun(defaults: UserDefaults = .standard, store: LocalModelStore = AgentResources.modelStore) -> Bool {
        if defaults.string(forKey: "AgentProbe") != nil { return false }
        if defaults.object(forKey: "ModelSetupPrompt") != nil, !defaults.bool(forKey: "ModelSetupPrompt") { return false }
        // An unreadable record asks again rather than staying silent.
        return (try? ModelSetupStore(url: store.setupURL).load()) == nil
    }
}
