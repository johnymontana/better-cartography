// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// Whether the Layout workspace is offered (owner decision D-7, #841): off
/// in Release builds until page items could be selected, moved and resized
/// (#849); since then on unless the tester turns off Settings › Show Layout
/// workspace. Always on in Debug builds. Presentation only: pages in a
/// document are kept, saved and undone either way.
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
        isAlwaysOn || storedValue(defaults)
    }

    /// The Settings switch as Release builds read it: an absent key is on
    /// (#849); only an explicit `false` hides the workspace.
    static func storedValue(_ defaults: UserDefaults) -> Bool {
        defaults.object(forKey: key) as? Bool ?? true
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
            // #847: the Layout menu goes with the workspace.
            if item.submenu?.title == "Layout" { item.isHidden = !enabled }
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
                 : "Pages, margins and bleed, and rectangles you can select, move and resize (View › Layout, ⇧⌘L).")
                .font(.callout)
                .foregroundStyle(.secondary)
        }
    }
}
