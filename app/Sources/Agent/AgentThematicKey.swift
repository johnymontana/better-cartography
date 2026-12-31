// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import SwiftUI

/// A historical preview of the actual class colors. A chat suggestion or a
/// requested palette alone cannot supply the classes or their counts.
struct AgentThematicKey: Equatable {
    struct Swatch: Equatable {
        let label, color: String
        let count: Int
    }

    let revision: UInt64
    let field, palette, explanation: String
    let classes: [Swatch]
    let missing, invalid: Swatch
    let legends: Int
    let domain: String

    init?(operation: String, outcome: Outcome) {
        guard operation == "style.thematic.preview",
              case .success(let revision, let result, _) = outcome,
              let spec = result["review"]?["spec"],
              result["review"]?["revision"] == .integer(Int64(clamping: revision)),
              let recipe = try? CatalogJSON.decode(ThematicRecipe.self, from: spec.jsonText),
              let report = try? CatalogJSON.decode(ThematicReport.self, from: result.jsonText),
              (1...24).contains(report.classes.count),
              report.classes.count == report.summary.counts.count else { return nil }
        let summary = report.summary
        guard (0...100_000).contains(summary.rows), (0...summary.rows).contains(summary.excluded),
              (0...summary.excluded).contains(summary.nulls),
              summary.counts.allSatisfy({ (0...summary.rows).contains($0) }),
              summary.counts.reduce(0, +) + summary.excluded == summary.rows else { return nil }
        self.revision = revision
        field = recipe.valueSql
        palette = recipe.palette?.name ?? "Custom colors"
        domain = summary.domain
        legends = report.affectedLegends.count
        classes = zip(report.classes, summary.counts).map { Swatch(label: $0.label, color: $0.color, count: $1) }
        missing = Swatch(label: "Missing", color: recipe.nullColor, count: summary.nulls)
        invalid = Swatch(label: "Invalid or unclassified", color: recipe.invalidColor, count: summary.excluded - summary.nulls)
        if recipe.method == "categorical" {
            explanation = "Use hue to identify groups without ranking them."
        } else if recipe.palette?.kind == "diverging" {
            explanation = "Read the two sides against the reference. Check the middle interval."
        } else {
            explanation = "Read from lower to higher values. Keep the same breaks when comparing years."
        }
    }
}

struct AgentThematicKeyView: View {
    let key: AgentThematicKey

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Class preview · revision \(key.revision)").font(.caption).foregroundStyle(.secondary)
            Text(verbatim: key.field).font(.callout.monospaced()).lineLimit(2)
            Text(verbatim: key.palette).font(.headline)
            Text(verbatim: key.explanation).font(.callout)
            ForEach(key.classes.indices, id: \.self) { index in
                swatch(key.classes[index])
            }
            Divider()
            swatch(key.missing)
            swatch(key.invalid)
            Text("Domain · \(key.domain)").font(.caption)
            Text("Linked legends affected · \(key.legends)").font(.caption)
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(10)
        .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
        .textSelection(.enabled)
    }

    private func swatch(_ item: AgentThematicKey.Swatch) -> some View {
        HStack(spacing: 8) {
            RoundedRectangle(cornerRadius: 3)
                .fill(thematicColor(item.color))
                .overlay(RoundedRectangle(cornerRadius: 3).strokeBorder(.primary.opacity(0.25)))
                .frame(width: 30, height: 22).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(verbatim: item.label)
                Text(verbatim: item.color).font(.caption.monospaced()).foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
            Text("\(item.count)").monospacedDigit().accessibilityLabel("\(item.count) features")
        }.accessibilityElement(children: .combine)
    }
}
