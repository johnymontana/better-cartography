// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import Observation
import SwiftUI

/// Host-owned Chat mode. Each request captures its capability scope before
/// preparation; changing this setting never widens a request already in flight.
@MainActor @Observable
final class AgentChatSettings {
    enum Mode: String, CaseIterable, Identifiable {
        case full
        case interactivePreview

        var id: String { rawValue }
        var title: String {
            switch self {
            case .full: "Full beta"
            case .interactivePreview: "Interactive preview"
            }
        }
    }

    static let shared = AgentChatSettings()
    static let modeDefaultsKey = "AgentChatCapabilityMode"

    @ObservationIgnored private let defaults: UserDefaults

    var mode: Mode {
        didSet { defaults.set(mode.rawValue, forKey: Self.modeDefaultsKey) }
    }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        mode = defaults.string(forKey: Self.modeDefaultsKey).flatMap(Mode.init(rawValue:)) ?? .full
    }

    /// A value snapshot for the next request, never a model or transcript choice.
    var capabilityScope: AgentCapabilityScope {
        switch mode {
        case .full: .full
        case .interactivePreview: .interactivePreview
        }
    }
}

/// One app-level Settings window, available without an open map or loaded model.
@MainActor
final class AgentChatSettingsWindowController: NSWindowController {
    init(settings: AgentChatSettings = .shared) {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 480, height: 498),
                              styleMask: [.titled, .closable], backing: .buffered, defer: true)
        window.title = "Settings"
        window.identifier = NSUserInterfaceItemIdentifier("AgentChatSettings")
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentViewController = NSHostingController(rootView: AgentChatSettingsView(settings: settings))
        super.init(window: window)
        window.center()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    func present() { showWindow(nil) }
}

private struct AgentChatSettingsView: View {
    @Bindable var settings: AgentChatSettings
    @State private var status = LocalProfileStatus.checking
    @State private var reload = UUID()

    var body: some View {
        Form {
            Section("Local models") {
                LocalProfileSummary(status: status)
                HStack {
                    Button("Models…") { NSApp.sendAction(#selector(AppDelegate.showModels(_:)), to: nil, from: nil) }
                    Button("Check Again") { reload = UUID() }
                }
            }
            Section("Chat") {
                Picker("Chat mode", selection: $settings.mode) {
                    ForEach(AgentChatSettings.Mode.allCases) { mode in
                        Text(mode.title).tag(mode)
                    }
                }
                .pickerStyle(.radioGroup)
                .accessibilityIdentifier("AgentChatMode")
                Text("Full beta offers all map operations currently available in Chat. Interactive preview offers a smaller set of styling and view operations.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                Text("Changes apply to your next Chat request. Chat reports operations that are unavailable.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            LayoutWorkspaceSettingsSection()
        }
        .formStyle(.grouped)
        .frame(width: 480, height: 498)
        .onReceive(NotificationCenter.default.publisher(for: .localProfilesUpdated)) { _ in reload = UUID() }
        .task(id: reload) {
            let result = await LocalProfileStatus.read()
            if !Task.isCancelled { status = result }
        }
    }
}
