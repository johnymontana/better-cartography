// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// The style of the selected vector layer, shown under the layer list: its
/// rules, each rule's symbol-layer stack and the selected symbol layer's
/// properties (`StyleEditor`). A locked layer's style is shown disabled.
struct StyleInspectorView: View {
    let state: DocumentState
    let document: MapDocument
    var selectedLayerID: String?

    var body: some View {
        if let id = selectedLayerID ?? state.selectedLayerID,
           let layer = state.layers.first(where: { $0.id == id }),
           layer.kind == "vector" {
            VStack(alignment: .leading, spacing: 0) {
                Divider()
                StyleEditor(
                    layerID: id, layerName: layer.name, revision: state.refreshGeneration,
                    // The engine refuses style edits to locked layers.
                    locked: state.isLocked(id), warnings: Self.warnings(state.renderWarnings, about: layer.name),
                    schemas: state.schemas, document: document)
                    .id(id)
                    .padding(12)
            }
        }
    }

    /// The render warnings that name the layer (`layer “Countries”: …`),
    /// without that prefix.
    static func warnings(_ all: [String], about layerName: String) -> [String] {
        let prefix = "layer “\(layerName)”: "
        return all.filter { $0.hasPrefix(prefix) }.map { String($0.dropFirst(prefix.count)) }
    }
}

extension StyleColor {
    /// The engine colour (8-bit sRGB, straight alpha) as a SwiftUI colour.
    var color: Color {
        Color(.sRGB, red: Double(r) / 255, green: Double(g) / 255, blue: Double(b) / 255,
              opacity: Double(a) / 255)
    }

    /// A SwiftUI colour converted to sRGB and rounded to 8 bits per channel;
    /// out-of-gamut components are clamped.
    init?(_ color: Color) {
        guard let c = NSColor(color).usingColorSpace(.sRGB) else { return nil }
        func byte(_ v: CGFloat) -> UInt8 { UInt8((min(max(v, 0), 1) * 255).rounded()) }
        self.init(r: byte(c.redComponent), g: byte(c.greenComponent), b: byte(c.blueComponent),
                  a: byte(c.alphaComponent))
    }

    /// `#rrggbb`, or `#rrggbbaa` when translucent: how the style JSON and
    /// style SQL write a colour.
    var hex: String {
        let rgb = String(format: "#%02x%02x%02x", r, g, b)
        return a == 255 ? rgb : rgb + String(format: "%02x", a)
    }

    static let black = StyleColor(r: 0, g: 0, b: 0, a: 255)
}

/// SQL literals for a constant property switched to SQL, so the expression
/// starts out giving what the constant gave.
enum SQLLiteral {
    static func color(_ c: StyleColor) -> String { string(c.hex) }

    /// `1.5`, `10`: no grouping, a point as the decimal separator.
    static func number(_ v: Double) -> String {
        v.formatted(.number.grouping(.never).precision(.fractionLength(0...6))
            .locale(Locale(identifier: "en_US_POSIX")))
    }

    static func string(_ s: String) -> String {
        "'" + s.replacingOccurrences(of: "'", with: "''") + "'"
    }
}
