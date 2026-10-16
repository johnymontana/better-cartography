// Better Cartography — proprietary, see app/LICENSE.
import AppKit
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
    private(set) var isOpeningSample = false {
        didSet { stateChanged?() }
    }
    private(set) var problem: String? {
        didSet { stateChanged?() }
    }
    @ObservationIgnored var stateChanged: (@MainActor () -> Void)?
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
         chooseModels: @escaping @MainActor () -> Void) {
        self.loadSample = loadSample
        self.sampleOpened = sampleOpened
        self.createMap = createMap
        self.chooseMap = chooseMap
        self.chooseModels = chooseModels
    }

    @discardableResult
    func openSample() -> Task<Void, Never>? {
        guard sampleTask == nil else { return nil }
        problem = nil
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

    func cancelSampleOpening() { sampleTask?.cancel() }
    func newMap() { if !isOpeningSample { createMap() } }
    func openMap() { if !isOpeningSample { chooseMap() } }
    func models() { if !isOpeningSample { chooseModels() } }
}

@MainActor
final class WelcomeWindowController: NSWindowController, NSWindowDelegate {
    let model: WelcomeModel

    init(loadSample: @escaping @MainActor () async throws -> Void,
         createMap: @escaping @MainActor () -> Void,
         chooseMap: @escaping @MainActor () -> Void,
         chooseModels: @escaping @MainActor () -> Void) {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 600),
                              styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: true)
        window.title = "Welcome to Better Cartography"
        window.identifier = NSUserInterfaceItemIdentifier("Welcome")
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentMinSize = NSSize(width: 520, height: 460)
        model = WelcomeModel(loadSample: loadSample, sampleOpened: { [weak window] in window?.close() },
                             createMap: createMap, chooseMap: chooseMap, chooseModels: chooseModels)
        super.init(window: window)
        window.delegate = self
        window.contentViewController = WelcomeViewController(model: model)
        window.center()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    func present() { showWindow(nil) }
    func windowWillClose(_ notification: Notification) { model.cancelSampleOpening() }
}

/// Standard AppKit controls expose the first-use actions directly to native
/// accessibility clients, including when no map or model is open.
@MainActor
private final class WelcomeViewController: NSViewController {
    private let model: WelcomeModel
    private let sampleButton = NSButton(title: "Open Sample", target: nil, action: nil)
    private let newButton = NSButton(title: "New Map", target: nil, action: nil)
    private let openButton = NSButton(title: "Open Map…", target: nil, action: nil)
    private let modelsButton = NSButton(title: "Models…", target: nil, action: nil)
    private let progress = NSProgressIndicator()
    private let progressRow = NSStackView()
    private let errorLabel = NSTextField(wrappingLabelWithString: "")
    private var wrappingLabels: [NSTextField] = []

    init(model: WelcomeModel) {
        self.model = model
        super.init(nibName: nil, bundle: nil)
        model.stateChanged = { [weak self] in self?.refresh() }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override func loadView() {
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 600, height: 600))
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        scroll.borderType = .noBorder
        let content = WelcomeContentView()
        content.translatesAutoresizingMaskIntoConstraints = false
        scroll.documentView = content

        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 18
        stack.detachesHiddenViews = true
        stack.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(stack)
        NSLayoutConstraint.activate([
            content.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            content.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            content.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
            stack.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 28),
            stack.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -28),
            stack.topAnchor.constraint(equalTo: content.topAnchor, constant: 28),
            stack.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -28),
        ])

        let header = verticalStack([
            label("Better Cartography", font: .systemFont(ofSize: 27, weight: .semibold)),
            label("Beta 0.5 · For invited testers", color: .secondaryLabelColor),
        ], spacing: 6)
        addFullWidth(header, to: stack)
        for field in header.arrangedSubviews { field.widthAnchor.constraint(equalTo: header.widthAnchor).isActive = true }
        addFullWidth(label("Start with a sample map, create a new map, or open your work. You can import, style, label, save and export without a model."), to: stack)

        configure(sampleButton, action: #selector(openSample), identifier: "WelcomeOpenSample")
        configure(newButton, action: #selector(newMap), identifier: "WelcomeNewMap")
        configure(openButton, action: #selector(openMap), identifier: "WelcomeOpenMap")
        configure(modelsButton, action: #selector(models), identifier: "WelcomeModels")
        sampleButton.keyEquivalent = "\r"
        sampleButton.keyEquivalentModifierMask = []
        sampleButton.bezelColor = .controlAccentColor
        sampleButton.nextKeyView = newButton
        newButton.nextKeyView = openButton
        openButton.nextKeyView = modelsButton
        modelsButton.nextKeyView = sampleButton
        let actions = NSStackView(views: [sampleButton, newButton, openButton])
        actions.spacing = 12
        stack.addArrangedSubview(actions)

        progress.style = .spinning
        progress.controlSize = .small
        progress.isDisplayedWhenStopped = false
        progress.setAccessibilityLabel("Opening your copy of the sample")
        progress.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            progress.widthAnchor.constraint(equalToConstant: 16),
            progress.heightAnchor.constraint(equalToConstant: 16),
        ])
        progressRow.orientation = .horizontal
        progressRow.alignment = .centerY
        progressRow.spacing = 8
        progressRow.addArrangedSubview(progress)
        progressRow.addArrangedSubview(label("Opening your copy of the sample…"))
        stack.addArrangedSubview(progressRow)

        errorLabel.textColor = .systemRed
        errorLabel.isSelectable = true
        errorLabel.setAccessibilityIdentifier("WelcomeSampleError")
        wrappingLabels.append(errorLabel)
        addFullWidth(errorLabel, to: stack)

        let export = verticalStack([
            label("Your first export", font: .boldSystemFont(ofSize: NSFont.systemFontSize)),
            label("1. Open the sample to explore styled terrain and labels."),
            label("2. Edit a style in the Inspector or move a label with the Labels Tool."),
            label("3. Choose File › Save, then File › Export… for PNG, TIFF or SVG."),
            label("Tetons sample — USGS public domain terrain, water and place data. Open Sample starts a fresh copy.",
                  font: .systemFont(ofSize: NSFont.smallSystemFontSize), color: .secondaryLabelColor),
        ], spacing: 7)
        addFullWidth(export, to: stack)
        for field in export.arrangedSubviews { field.widthAnchor.constraint(equalTo: export.widthAnchor).isActive = true }

        let modelNotice = label("Optional: choose an on-device model for Chat. Model setup stays in Models; no download starts here.", color: .secondaryLabelColor)
        let models = NSStackView(views: [modelsButton, modelNotice])
        models.alignment = .top
        models.spacing = 12
        modelsButton.setContentCompressionResistancePriority(.required, for: .horizontal)
        addFullWidth(models, to: stack)
        view = scroll
        refresh()
    }

    override func viewDidAppear() {
        super.viewDidAppear()
        view.window?.defaultButtonCell = sampleButton.cell as? NSButtonCell
        view.window?.initialFirstResponder = sampleButton
    }

    override func viewDidLayout() {
        super.viewDidLayout()
        for field in wrappingLabels where field.bounds.width > 0 {
            if field.preferredMaxLayoutWidth != field.bounds.width {
                field.preferredMaxLayoutWidth = field.bounds.width
            }
        }
    }

    private func refresh() {
        guard isViewLoaded else { return }
        let busy = model.isOpeningSample
        for button in [sampleButton, newButton, openButton, modelsButton] { button.isEnabled = !busy }
        progressRow.isHidden = !busy
        if busy { progress.startAnimation(nil) } else { progress.stopAnimation(nil) }
        errorLabel.stringValue = model.problem ?? ""
        errorLabel.isHidden = model.problem == nil
    }

    private func label(_ text: String, font: NSFont = .systemFont(ofSize: NSFont.systemFontSize),
                       color: NSColor = .labelColor) -> NSTextField {
        let field = NSTextField(wrappingLabelWithString: text)
        field.font = font
        field.textColor = color
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        wrappingLabels.append(field)
        return field
    }

    private func verticalStack(_ views: [NSView], spacing: CGFloat) -> NSStackView {
        let stack = NSStackView(views: views)
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = spacing
        return stack
    }

    private func addFullWidth(_ child: NSView, to stack: NSStackView) {
        stack.addArrangedSubview(child)
        child.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
    }

    private func configure(_ button: NSButton, action: Selector, identifier: String) {
        button.target = self
        button.action = action
        button.bezelStyle = .rounded
        button.setAccessibilityIdentifier(identifier)
    }

    @objc private func openSample() { model.openSample() }
    @objc private func newMap() { model.newMap() }
    @objc private func openMap() { model.openMap() }
    @objc private func models() { model.models() }
}

private final class WelcomeContentView: NSView {
    override var isFlipped: Bool { true }
}
