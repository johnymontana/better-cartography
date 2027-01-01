// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI
import Observation

/// Preserve the existing explicit probe and model-setup suppression flags.
/// File-open and restoration events are owned by NSDocumentController, not this
/// policy; AppKit asks for an untitled document only when neither supplies one.
enum WelcomeLaunchPolicy {
    static func shouldPresentAutomatically(defaults: UserDefaults = .standard) -> Bool {
        guard defaults.string(forKey: "AgentProbe") == nil else { return false }
        if defaults.object(forKey: "ModelSetupPrompt") != nil,
           !defaults.bool(forKey: "ModelSetupPrompt") { return false }
        return true
    }
}

/// Own the asynchronous sample request so closing Welcome cancels it, repeated
/// clicks cannot create duplicate documents, and a failed load remains retryable.
@MainActor @Observable
final class WelcomeModel {
    private(set) var isOpeningSample = false
    @ObservationIgnored var announce: ((String) -> Void)?
    private(set) var failureCount = 0
    private(set) var problem: String? {
        didSet {
            guard let problem else { return }
            failureCount &+= 1
            announce?(problem)
        }
    }
    @ObservationIgnored private var recentTask: Task<Void, Never>?
    private(set) var recentMaps: [URL] = []
    private(set) var openingRecent: URL?
    private(set) var failedRecent: URL?
    var isOpening: Bool { isOpeningSample || openingRecent != nil }
    @ObservationIgnored private let recentURLs: @MainActor () -> [URL]
    @ObservationIgnored private let loadRecent: @MainActor (URL) async throws -> Void

    func refreshRecents() {
        var seen = Set<URL>()
        recentMaps = recentURLs().filter {
            $0.isFileURL && $0.pathExtension.lowercased() == "bcarto" && seen.insert($0.standardizedFileURL).inserted
        }
    }

    @discardableResult
    func openRecent(_ url: URL) -> Task<Void, Never>? {
        guard (recentMaps.contains(url) || failedRecent == url), !isOpening else { return nil }
        openingRecent = url
        problem = nil
        failedRecent = nil
        let task = Task { [self] in
            defer { openingRecent = nil; recentTask = nil }
            do {
                try Task.checkCancellation()
                try await loadRecent(url)
                try Task.checkCancellation()
                sampleOpened()
            } catch {
                let failure = error as NSError
                guard !Task.isCancelled, !(error is CancellationError),
                      !(failure.domain == NSCocoaErrorDomain && failure.code == NSUserCancelledError) else { return }
                failedRecent = url
                problem = failure.localizedDescription.contains(url.lastPathComponent)
                    ? failure.localizedDescription
                    : "Couldn’t open \(url.lastPathComponent). \(failure.localizedDescription)"
            }
        }
        recentTask = task
        return task
    }

    static func openDocument(_ url: URL) async throws {
        let _: Void = try await withCheckedThrowingContinuation { continuation in
            NSDocumentController.shared.openDocument(withContentsOf: url, display: true) { opened, _, error in
                if let error { continuation.resume(throwing: error) }
                else if opened != nil { continuation.resume() }
                else { continuation.resume(throwing: CancellationError()) }
            }
        }
    }
    @ObservationIgnored private var sampleTask: Task<Void, Never>?
    @ObservationIgnored private let loadSample: @MainActor () async throws -> Void
    @ObservationIgnored private let sampleOpened: @MainActor () -> Void
    @ObservationIgnored private let createMap: @MainActor () -> Void
    @ObservationIgnored private let chooseMap: @MainActor () -> Void
    @ObservationIgnored private let chooseModels: @MainActor () -> Void

    init(loadSample: @escaping @MainActor () async throws -> Void,
         sampleOpened: @escaping @MainActor () -> Void,
         createMap: @escaping @MainActor () -> Void,
         chooseMap: @escaping @MainActor () -> Void,
         chooseModels: @escaping @MainActor () -> Void,
         recentURLs: @escaping @MainActor () -> [URL] = { NSDocumentController.shared.recentDocumentURLs },
         openRecent: @escaping @MainActor (URL) async throws -> Void = { try await WelcomeModel.openDocument($0) }) {
        self.recentURLs = recentURLs
        self.loadRecent = openRecent
        self.loadSample = loadSample
        self.sampleOpened = sampleOpened
        self.createMap = createMap
        self.chooseMap = chooseMap
        self.chooseModels = chooseModels
    }

    @discardableResult
    func openSample() -> Task<Void, Never>? {
        guard !isOpening, sampleTask == nil else { return nil }
        problem = nil
        failedRecent = nil
        isOpeningSample = true
        let task = Task { [self] in
            defer { sampleTask = nil; isOpeningSample = false }
            do {
                try Task.checkCancellation()
                try await loadSample()
                try Task.checkCancellation()
                sampleOpened()
            } catch is CancellationError {
                // Closing the window withdraws this request without an error.
            } catch {
                guard !Task.isCancelled else { return }
                let native = error as NSError
                let description = native.localizedDescription
                let recovery = native.localizedRecoverySuggestion?.trimmingCharacters(in: .whitespacesAndNewlines)
                if let recovery, !recovery.isEmpty,
                   !description.localizedCaseInsensitiveContains(recovery) {
                    problem = "\(description)\n\(recovery)"
                } else {
                    problem = description
                }
            }
        }
        sampleTask = task
        return task
    }

    func cancelOpening() {
        sampleTask?.cancel()
        // AppKit owns an in-flight file open. Withdraw only the Welcome response.
        recentTask?.cancel()
    }
    func newMap() { if !isOpening { createMap() } }
    func openMap() { if !isOpening { chooseMap() } }
    func models() { if !isOpening { chooseModels() } }
}

@MainActor
final class WelcomeWindowController: NSWindowController, NSWindowDelegate {
    let model: WelcomeModel

    init(loadSample: @escaping @MainActor () async throws -> Void,
         createMap: @escaping @MainActor () -> Void,
         chooseMap: @escaping @MainActor () -> Void,
         chooseModels: @escaping @MainActor () -> Void,
         recentURLs: @escaping @MainActor () -> [URL] = { NSDocumentController.shared.recentDocumentURLs }) {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 760, height: 530),
                              styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: true)
        window.title = "Welcome to Better Cartography"
        window.identifier = NSUserInterfaceItemIdentifier("Welcome")
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        model = WelcomeModel(loadSample: loadSample, sampleOpened: { [weak window] in window?.close() },
                             createMap: createMap, chooseMap: chooseMap, chooseModels: chooseModels, recentURLs: recentURLs)
        super.init(window: window)
        window.delegate = self
        model.announce = { [weak window] message in
            guard let window, window.isVisible else { return }
            NSAccessibility.post(element: window, notification: .announcementRequested,
                userInfo: [.announcement: message, .priority: NSAccessibilityPriorityLevel.medium.rawValue])
        }
        let host = NSHostingController(rootView: StudioWelcome(model: model, reference: BundledSampleLoader.preview(),
            setup: WelcomeSetup.current,
            showHelp: { NSApp.sendAction(#selector(AppDelegate.showStudioHelp(_:)), to: nil, from: nil) }))
        host.sizingOptions = [.minSize]
        window.contentViewController = host
        window.contentMinSize = NSSize(width: 680, height: 440)
        window.setContentSize(NSSize(width: 760, height: 530))
        window.center()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    func present() { model.refreshRecents(); showWindow(nil) }

    func windowDidBecomeKey(_ notification: Notification) {
        model.refreshRecents()
        if let host = window?.contentViewController as? NSHostingController<StudioWelcome> {
            host.rootView.setup = WelcomeSetup.current
        }
    }
    func windowWillClose(_ notification: Notification) { model.cancelOpening() }
}

/// Read saved preferences only. Do not create a provider or claim that a
/// recorded choice implies a verified installation or runtime availability.
enum WelcomeSetup {
    @MainActor static var current: String {
        let store = AgentResources.modelStore
        return summary(at: store.setupURL, profileURL: store.profileURL)
    }

    static func summary(at url: URL, profileURL: URL? = nil) -> String {
        do {
            // Models updates profile.json independently of the first-run answer.
            if let profileURL, let profile = try ProfileStore(url: profileURL).load() {
                return "Selected profile · \(profile.name)"
            }
            guard let choice = try ModelSetupStore(url: url).load() else { return "No model choice recorded" }
            switch choice.kind {
            case .none: return "Manual editing selected"
            case .system: return "Setup choice · System model"
            case .profile(let id): return "Setup choice · \(id)"
            }
        } catch { return "Model choice unavailable" }
    }
}

@MainActor
struct StudioWelcome: View {
    let model: WelcomeModel
    let reference: NSImage?
    var setup: String
    let showHelp: () -> Void

    var body: some View {
        HStack(spacing: 0) {
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 20) {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Better Cartography").font(.system(.title, design: .rounded, weight: .semibold))
                                .accessibilityAddTraits(.isHeader)
                            Text("Beta 0.5 · For invited testers").foregroundStyle(.secondary)
                        }
                        HStack(spacing: 10) {
                            Button("New Map", systemImage: "doc.badge.plus") { model.newMap() }
                                .buttonStyle(.borderedProminent)
                                .accessibilityIdentifier("WelcomeNewMap")
                                .help("New Map (⌘N)")
                            Button("Open Map…", systemImage: "folder") { model.openMap() }
                                .accessibilityIdentifier("WelcomeOpenMap")
                                .help("Open Map (⌘O)")
                        }
                        .controlSize(.large)
                        .disabled(model.isOpening)
                        if let problem = model.problem {
                            VStack(alignment: .leading, spacing: 8) {
                                StudioNotice(text: problem, isError: true)
                                    .accessibilityIdentifier(model.failedRecent == nil ? "WelcomeSampleError" : "WelcomeRecentError")
                                if let failed = model.failedRecent {
                                    HStack {
                                        Button("Try Again") { model.openRecent(failed) }
                                        Button("Locate Map…") { model.openMap() }
                                    }
                                }
                            }
                            .id("WelcomeProblem")
                        }
                        recent
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(26)
                }
                .onChange(of: model.failureCount) {
                    proxy.scrollTo("WelcomeProblem", anchor: .top)
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) { footer }
            Divider()
            sample
                .frame(width: 295)
                .background(.regularMaterial)
        }
        .frame(minWidth: 680, minHeight: 440)
        .onAppear { model.refreshRecents() }
    }

    private var recent: some View {
        VStack(alignment: .leading, spacing: 8) {
            StudioHeading("Recent maps")
            if model.recentMaps.isEmpty {
                Text("Maps you save or open on this Mac appear here.")
                    .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            ForEach(model.recentMaps, id: \.self) { url in
                Button { model.openRecent(url) } label: {
                    HStack(spacing: 10) {
                        Image(systemName: model.failedRecent == url ? "exclamationmark.triangle" : "map")
                            .frame(width: 24)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(url.deletingPathExtension().lastPathComponent).fontWeight(.medium)
                                .lineLimit(1).truncationMode(.middle)
                            Text((url.deletingLastPathComponent().path as NSString).abbreviatingWithTildeInPath)
                                .lineLimit(1).truncationMode(.middle).font(.callout).foregroundStyle(.secondary)
                        }
                        Spacer()
                        if model.openingRecent == url { CartoBusyIndicator(progress: nil) }
                    }
                    .padding(.vertical, 5).contentShape(Rectangle())
                }
                .buttonStyle(.plain).disabled(model.isOpening)
                .help(url.path)
                .accessibilityLabel("Open \(url.lastPathComponent)")
                .accessibilityValue(model.openingRecent == url ? "Opening \(url.lastPathComponent)" :
                                    model.failedRecent == url ? "Unavailable, \(url.path)" : url.path)
            }
        }
    }

    private var footer: some View {
        VStack(alignment: .leading, spacing: 10) {
            Divider()
            HStack(alignment: .center, spacing: 10) {
                VStack(alignment: .leading, spacing: 3) {
                    Text("Optional assistant").fontWeight(.medium)
                    Text(setup).font(.callout).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer()
                Button("Models…") { model.models() }.disabled(model.isOpening)
                    .accessibilityIdentifier("WelcomeModels")
                Button("Help", systemImage: "questionmark.circle", action: showHelp)
                    .labelStyle(.iconOnly).help("Better Cartography Help (⌘/)")
            }
        }
        .padding(.horizontal, 26).padding(.bottom, 20)
        .background(Color(nsColor: .windowBackgroundColor))
    }

    private var sample: some View {
        GeometryReader { geometry in
            samplePreview(availableHeight: geometry.size.height)
        }
    }

    private func samplePreview(availableHeight: CGFloat) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                StudioHeading("Explore a sample")
                if let reference {
                    Image(nsImage: reference).resizable().scaledToFit()
                        .frame(maxWidth: .infinity, maxHeight: max(130, min(270, availableHeight - 267)))
                        .accessibilityLabel("Tetons sample reference map with shaded relief, water and town labels")
                        .shadow(color: .black.opacity(0.14), radius: 5, y: 2)
                } else {
                    Label("Preview unavailable", systemImage: "photo")
                        .foregroundStyle(.secondary)
                }
                StudioHeading("The Tetons", isTarget: true)
                Text("Try a different river stroke or move a town label. Each opening creates a fresh copy.")
                    .fixedSize(horizontal: false, vertical: true)
                Text("USGS public domain terrain, water and place data")
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 22)
            .padding(.top, 22)
            .padding(.bottom, 6)
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            HStack {
                Button("Open Sample") { model.openSample() }
                    .controlSize(.large).accessibilityIdentifier("WelcomeOpenSample")
                    .keyboardShortcut(.defaultAction)
                    .accessibilityValue(model.isOpeningSample ? "Opening sample" : "Creates a new copy")
                    .disabled(model.isOpening)
                if model.isOpeningSample {
                    CartoBusyIndicator(progress: nil)
                }
                Spacer()
            }
            .padding(.horizontal, 22).padding(.bottom, 20).padding(.top, 6)
        }
    }
}
// MARK: - Offline Help

@MainActor
struct StudioHelp: View {
    let mode: StudioMode
    let welcome: () -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    StudioHeading("Better Cartography Help", isTarget: true)
                    Spacer()
                    Button("Show Welcome", action: welcome)
                }
                Text("New and existing maps open in Workbench. Use the toolbar or the View menu to switch rooms in the same document. Your layers, selection and Undo history travel with you.")
                ForEach([mode] + StudioMode.allCases.filter { $0 != mode }, id: \.rawValue) { item in
                    Divider()
                    HStack {
                        StudioHeading(item.title)
                        Spacer()
                        Text("⌘\(item.key)").foregroundStyle(.secondary).monospacedDigit()
                    }
                    Text(description(item)).fixedSize(horizontal: false, vertical: true)
                }
                Divider()
                StudioHeading("Save and reopen a map")
                Text("Choose Open Sample in Welcome, then File → Save. To work on two maps side by side, use File → Open or File → New Map. Each window has its own tools and selection. Use View → Inspector or Toggle Layers Sidebar to bring back a hidden panel.")
                    .fixedSize(horizontal: false, vertical: true)
                StudioHeading("Your first export")
                Text("Select Rivers in Layers and choose View → Style. Change the stroke width in points and press Return. Choose File → Export for PNG, TIFF or SVG. To compose a page instead, choose View → Layout (⇧⌘L) when available.")
                    .fixedSize(horizontal: false, vertical: true)
                StudioHeading("Working offline")
                Text("New Map, Open Map, styling and export work without a model. Models… manages optional on-device assistance. Press ⌘K in the map editor to ask a question. Escape dismisses a focused draft without sending it.")
                    .fixedSize(horizontal: false, vertical: true)
            }
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(24)
        }
        .frame(minWidth: 360, minHeight: 300)
    }

    private func description(_ item: StudioMode) -> String {
        switch item {
        case .workbench: "Choose a layer, then View → Attribute Table (⌥⌘T) to inspect its features. Open Catalog or Geoprocessing from View. Press ⌘1 to return to the editor."
        case .drawing: "On a map, choose View → Labels Tool and drag a name to place it. Press Escape during the drag to cancel. Return to Workbench to restore your panels."
        case .proof: "Review the selected page or the current map. Checking a map here creates no page. Return to Workbench to make edits."
        }
    }
}
