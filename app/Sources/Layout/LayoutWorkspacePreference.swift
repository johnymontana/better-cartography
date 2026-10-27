// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// Whether the Layout workspace is offered (owner decision D-7, #841): a
/// preview in Release builds, off until the tester turns on Settings › Show
/// Layout workspace; always on in Debug builds. Presentation only: pages in
/// a document are kept, saved and undone either way.
enum LayoutWorkspacePreference {
    static let key = "ShowLayoutWorkspace"
    /// Posted on the main thread when the setting changes; map windows add
    /// or remove their Layout tab.
    static let didChange = Notification.Name("LayoutWorkspacePreferenceDidChange")

    /// Debug builds always show the workspace.
    static var isAlwaysOn: Bool {
        #if DEBUG
        true
        #else
        false
        #endif
    }

    static func isEnabled(_ defaults: UserDefaults = .standard) -> Bool {
        isAlwaysOn || defaults.bool(forKey: key)
    }

    @MainActor static func set(_ enabled: Bool, defaults: UserDefaults = .standard) {
        defaults.set(enabled, forKey: key)
        updateMenu(NSApp?.mainMenu, defaults: defaults)
        NotificationCenter.default.post(name: didChange, object: nil)
    }

    /// Show View › Layout only while the workspace is offered. Its
    /// validation (`MapWindowController.validateMenuItem`) also disables it
    /// then, and `showLayout()` refuses, so ⇧⌘L does nothing in Release
    /// until the preference is on.
    @MainActor static func updateMenu(_ menu: NSMenu?, defaults: UserDefaults = .standard) {
        guard let menu else { return }
        let enabled = isEnabled(defaults)
        for item in menu.items {
            if item.action == #selector(MapWindowController.toggleLayout(_:)) { item.isHidden = !enabled }
            updateMenu(item.submenu, defaults: defaults)
        }
    }
}

/// Settings › Layout: the D-7 preview switch.
@MainActor
struct LayoutWorkspaceSettingsSection: View {
    @State private var enabled = LayoutWorkspacePreference.isEnabled()

    var body: some View {
        Section("Layout") {
            Toggle("Show Layout workspace", isOn: Binding(get: { enabled }, set: { value in
                enabled = value
                LayoutWorkspacePreference.set(value)
            }))
            .disabled(LayoutWorkspacePreference.isAlwaysOn)
            .accessibilityIdentifier("ShowLayoutWorkspace")
            Text(LayoutWorkspacePreference.isAlwaysOn
                 ? "Development builds always show the Layout workspace (View › Layout, ⇧⌘L)."
                 : "A preview: pages, margins and bleed (View › Layout, ⇧⌘L). Artwork on pages comes in a later build.")
                .font(.callout)
                .foregroundStyle(.secondary)
        }
    }
}
