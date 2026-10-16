import Foundation

/// D3, #764. Widths describe the OUTER window frame in logical points.
/// These initial thresholds are explicit design constants, not native measurements.
enum ConceptLayout {
    static let minimumWindowWidth: CGFloat = 800
    static let minimumWindowHeight: CGFloat = 500
    static let inspectorCollapseWidth: CGFloat = 1100
    static let sidebarCollapseWidth: CGFloat = 900

    struct State: Equatable {
        let inspectorDocked: Bool
        let sidebarDocked: Bool
        let compactAssistant: Bool
    }

    static func resolve(windowWidth: CGFloat, inspectorRequested: Bool,
                        sidebarRequested: Bool, pendingInspectorEdit: Bool) -> State {
        State(inspectorDocked: pendingInspectorEdit || (inspectorRequested && windowWidth >= inspectorCollapseWidth),
              sidebarDocked: sidebarRequested && windowWidth >= sidebarCollapseWidth
                && (!pendingInspectorEdit || windowWidth >= inspectorCollapseWidth),
              compactAssistant: windowWidth < inspectorCollapseWidth)
    }
}

struct ConceptLaunchOptions {
    enum ArgumentError: Error, CustomStringConvertible {
        case invalidSize
        var description: String { "--size requires one finite positive WxH size in logical points (for example 800x500)" }
    }

    let demo: String?
    let windowSize: CGSize?

    init(arguments: [String]) throws {
        let indices = arguments.indices.filter { arguments[$0] == "--size" }
        guard indices.count <= 1 else { throw ArgumentError.invalidSize }
        var explicit: CGSize?
        if let index = indices.first {
            guard index + 1 < arguments.count else { throw ArgumentError.invalidSize }
            let parts = arguments[index + 1].split(separator: "x", omittingEmptySubsequences: false)
            guard parts.count == 2, let width = Double(parts[0]), let height = Double(parts[1]),
                  width.isFinite, height.isFinite, width > 0, height > 0 else { throw ArgumentError.invalidSize }
            explicit = CGSize(width: max(width, ConceptLayout.minimumWindowWidth),
                              height: max(height, ConceptLayout.minimumWindowHeight))
        }
        if let index = arguments.firstIndex(of: "--demo"), index + 1 < arguments.count {
            demo = arguments[index + 1]
        } else { demo = nil }
        let compactWidths: [String: CGFloat] = ["compact-800": 800, "compact-900": 900,
                                               "compact-1100": 1100, "compact-edit": 800]
        windowSize = explicit ?? demo.flatMap { compactWidths[$0] }.map { CGSize(width: $0, height: 500) }
    }
}
