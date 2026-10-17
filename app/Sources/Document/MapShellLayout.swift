// Better Cartography — proprietary, see app/LICENSE.
import Foundation

enum MapInspectorTab: String, CaseIterable, Codable {
    case style, data, history, assistant
    var title: String { rawValue.capitalized }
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
    static func resolve(windowWidth: CGFloat, inspectorRequested: Bool,
                        sidebarRequested: Bool, pendingInspectorEdit: Bool,
                        pendingSidebarEdit: Bool = false) -> State {
        State(inspectorDocked: pendingInspectorEdit || (inspectorRequested && windowWidth >= inspectorCollapseWidth),
              sidebarDocked: pendingSidebarEdit || (sidebarRequested && windowWidth >= sidebarCollapseWidth
                && (!pendingInspectorEdit || windowWidth >= inspectorCollapseWidth)))
    }
}

enum MapShellOverlay: Equatable { case layers, inspector }
