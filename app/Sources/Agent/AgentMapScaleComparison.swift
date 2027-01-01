// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// Both sizes come from the current, revision-bound map proposal pixels.
struct AgentMapScaleComparison: View {
    let before, after: NSImage
    let targets: [String]
    @State private var reduced = true
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Picker("Size", selection: $reduced) {
                    Text("Reduced").tag(true)
                    Text("Actual preview pixels").tag(false)
                }.pickerStyle(.segmented).frame(width: 305)
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            ScrollView([.horizontal, .vertical]) {
                HStack(alignment: .top, spacing: 16) {
                    sample("Before", before)
                    sample("Proposed", after)
                }
            }.frame(width: 670, height: 420)
            Text("Which feature stands out first? Trace thin lines and check names, boundaries and relief.")
            Text("Affected layer IDs · " + targets.joined(separator: ", "))
                .lineLimit(3).font(.caption.monospaced()).textSelection(.enabled)
        }.frame(width: 670).padding(20)
    }

    private func sample(_ title: String, _ image: NSImage) -> some View {
        let pixels = CGFloat(image.representations.first?.pixelsWide ?? Int(image.size.width))
        return VStack(alignment: .leading, spacing: 6) {
            Text(title).font(.headline)
            Image(nsImage: image).resizable().scaledToFit()
                .frame(width: reduced ? min(320, pixels / 2) : pixels)
                .accessibilityLabel(title + " map")
        }
    }
}
