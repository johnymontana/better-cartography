// Better Cartography — proprietary, see app/LICENSE.
import Foundation

enum MapInspectorTab: String, CaseIterable, Codable {
    case style, data, history, brief, assistant
    var title: String { self == .assistant ? "Chat" : rawValue.capitalized }
}

/// D3 widths are logical OUTER window points. Native measurements qualify them.
enum MapShellLayout {
    static let minimumWindowWidth: CGFloat = 800
    static let minimumWindowHeight: CGFloat = 500
    static let inspectorCollapseWidth: CGFloat = 1100
    static let sidebarCollapseWidth: CGFloat = 900
    struct State: Equatable {
        let inspectorDocked: Bool
        let sidebarDocked: Bool
    }
    /// Resolve the displayed sizes without replacing a user's divider choices.
    /// Keep both draft owners visible even when that leaves a narrower canvas.
    static func fitted(_ preferences: MapShellPreferences, in size: CGSize, state: State,
                       divider: CGFloat, table: Bool) -> MapShellPreferences {
        var result = preferences.bounded(contentSize: size)
        let available = size.width - divider * 2
        let minimumPanels: CGFloat = (state.sidebarDocked ? 220 : 0) + (state.inspectorDocked ? 300 : 0)
        let center = min(table ? 420 : 360, max(160, available - minimumPanels))
        var room = available - center
        if state.sidebarDocked {
            result.sidebarWidth = min(result.sidebarWidth, max(220, room - (state.inspectorDocked ? 300 : 0)))
            room -= result.sidebarWidth
        }
        if state.inspectorDocked {
            result.inspectorWidth = min(result.inspectorWidth, max(300, room))
        }
        result.tableHeight = min(result.tableHeight, max(160, size.height - divider - 180))
        return result
    }

    static func resolve(windowWidth: CGFloat, inspectorRequested: Bool,
                        sidebarRequested: Bool, pendingInspectorEdit: Bool,
                        pendingSidebarEdit: Bool = false) -> State {
        State(inspectorDocked: pendingInspectorEdit || (inspectorRequested && windowWidth >= inspectorCollapseWidth),
              sidebarDocked: pendingSidebarEdit || (sidebarRequested && windowWidth >= sidebarCollapseWidth
                && (!pendingInspectorEdit || windowWidth >= inspectorCollapseWidth)))
    }
}

enum MapShellOverlay: Equatable { case layers, inspector }
