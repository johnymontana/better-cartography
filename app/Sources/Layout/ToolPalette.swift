// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The Layout canvas's tools (#858): Select (V) selects, moves and resizes
/// page items (#849); Edit Anchors (A) edits a path's nodes and handles
/// (#861); Pen (P) draws a Bézier path; Text arrives with #864
/// and is shown unavailable until then. The SF Symbols are the concept's
/// (`design/native-v0.2`, `Tool.symbol`).
enum LayoutTool: String, CaseIterable, Identifiable {
    case select, anchor, pen, text
    var id: String { rawValue }

    var symbol: String {
        switch self {
        case .select: "cursorarrow"
        case .anchor: "cursorarrow.and.square.on.square.dashed"
        case .pen: "pencil.tip.crop.circle.badge.plus"
        case .text: "textformat"
        }
    }

    var title: String {
        switch self {
        case .select: "Select"
        case .anchor: "Edit Anchors"
        case .pen: "Pen"
        case .text: "Text"
        }
    }

    /// The key that chooses it on the focused canvas, without modifiers.
    var key: Character? {
        switch self {
        case .select: "v"
        case .anchor: "a"
        case .pen: "p"
        case .text: nil
        }
    }

    /// Whether the tool can be chosen in this build.
    var isAvailable: Bool { self != .text }

    /// The tool a key chooses: V, A and P, either case.
    static func forKey(_ characters: String?) -> LayoutTool? {
        guard let characters, characters.count == 1, let key = characters.lowercased().first else { return nil }
        return allCases.first { $0.key == key && $0.isAvailable }
    }

    var help: String {
        switch self {
        case .select: "Select (V): select, move and resize items on the page"
        case .anchor: "Edit Anchors (A): click an anchor of the selected path, drag it or its handles; the path bar converts, adds, deletes, splits, joins and reverses"
        case .pen: "Pen (P): click for a corner, drag for a smooth node, click the first node to close, Return to finish, Escape to discard"
        case .text: "Text is not available yet"
        }
    }
}

/// The tool palette at the canvas's top left, beside Add Rectangle: one
/// button per tool, the chosen one highlighted; Text is disabled and says
/// why.
@MainActor
struct LayoutToolPalette: View {
    let model: LayoutWorkspaceModel

    var body: some View {
        HStack(spacing: 2) {
            ForEach(LayoutTool.allCases) { tool in
                let chosen = model.tool == tool
                Button { model.chooseTool(tool) } label: {
                    Image(systemName: tool.symbol)
                        .frame(width: 28, height: 22)
                        .foregroundStyle(chosen ? Color.white : Color.primary)
                        .background(chosen ? Color.accentColor : Color.clear, in: RoundedRectangle(cornerRadius: 5))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!tool.isAvailable)
                .help(tool.help)
                .accessibilityLabel(tool.title)
                .accessibilityHint(tool.isAvailable ? tool.help : "Not available yet")
                .accessibilityAddTraits(chosen ? .isSelected : [])
            }
        }
        .padding(3)
        .cartoFloatingSurface(in: RoundedRectangle(cornerRadius: 8))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Tools")
    }
}
