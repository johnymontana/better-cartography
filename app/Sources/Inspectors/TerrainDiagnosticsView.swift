// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// Preserve complete engine diagnostics, including long identifiers and repair
/// guidance. A sheet bounds the height; an inspector uses its existing scroll view.
/// Keep each message a plain text accessibility element (#299, #426).
struct TerrainDiagnosticsView: View {
    let messages: [String]
    var maximumHeight: CGFloat? = nil

    var body: some View {
        if !messages.isEmpty {
            if let maximumHeight {
                ViewThatFits(in: .vertical) {
                    text
                    ScrollView(.vertical) {
                        text
                    }
                    .scrollBounceBehavior(.basedOnSize)
                    .frame(height: maximumHeight)
                }
                .frame(maxHeight: maximumHeight)
                // Match the capped ideal height used by AppKit's hosting
                // controller instead of expanding into a later height proposal.
                .fixedSize(horizontal: false, vertical: true)
            } else {
                text
            }
        }
    }

    private var text: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(messages.enumerated()), id: \.offset) { _, message in
                Text(verbatim: message)
                    .font(.caption)
                    .lineLimit(nil)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .textSelection(.enabled)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
    }
}
