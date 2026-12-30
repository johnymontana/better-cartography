// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// Inspect the immutable preview. Highlighting a class never replaces the
/// table selection or applies a style to a subset of the layer.
struct ClassificationReview: View {
    @Bindable var model: ThematicInspectorModel
    let report: ThematicReport
    private var summary: ThematicReport.Summary { report.summary }
    private var legend: ThematicReport.Legend? { report.legends.first { $0.id == model.legendID } }
    private var active: Int? {
        guard let id = model.highlighted else { return nil }
        return report.classes.firstIndex { $0.id.utf8.elementsEqual(id.utf8) }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text("Distribution").font(.headline)
                    Spacer()
                    Text("\(summary.rows) source rows").monospacedDigit()
                }
                if !summary.histogram.isEmpty {
                    Text("Range · \(summary.domain)").font(.callout).foregroundStyle(.secondary)
                    ThematicHistogram(counts: summary.histogram)
                        .font(.callout).foregroundStyle(.secondary)
                }
                Text("\(summary.rows - summary.excluded) classified + \(summary.excluded) excluded")
                    .monospacedDigit().fontWeight(.medium)
                if summary.excluded > 0 || summary.negative > 0 {
                    Text("\(summary.nulls) null · \(summary.invalid) invalid · \(summary.nonFinite) nonfinite · \(summary.zeroDenominators) zero divisors")
                    if summary.negative > 0 { Text("\(summary.negative) negative values included") }
                }
                Divider()
                destination
                classRows
                if report.members == nil {
                    Text("An imported rowid field hides the feature IDs. Class counts are still available.")
                }
                if let legend { legendComparison(legend) }
                if let sizes = report.sizes { MagnitudeReadout(report: sizes) }
                checks
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(.trailing, 7)
        }
    }

    @ViewBuilder private var destination: some View {
        if report.legends.isEmpty {
            Label("No page legend", systemImage: "list.bullet.rectangle").font(.headline)
            Text("Use Layout → Add Legend on a page with a map frame.").foregroundStyle(.secondary)
        } else {
            Picker("Compare legend", selection: $model.legendID) {
                Text("Choose a page…").tag(String?.none)
                ForEach(report.legends.indices, id: \.self) { index in
                    let target = report.legends[index]
                    Text("\(index + 1) · \(target.page) / \(target.name)").tag(Optional(target.id))
                }
            }
            Text("Apply updates the layer in all linked legends.").font(.callout).foregroundStyle(.secondary)
        }
    }

    private var classRows: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text("\(report.classes.count) classes").font(.headline)
                Spacer()
                Text("Features").foregroundStyle(.secondary)
            }
            ForEach(report.classes.indices, id: \.self) { index in
                let item = report.classes[index]
                let selected = active == index
                let count = summary.counts[index]
                Button {
                    model.highlighted = selected ? nil : item.id
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: selected ? "chevron.down" : "chevron.right")
                            .font(.caption).foregroundStyle(.secondary)
                        RoundedRectangle(cornerRadius: 3)
                            .fill(thematicColor(item.color))
                            .overlay(RoundedRectangle(cornerRadius: 3).stroke(.primary.opacity(0.18)))
                            .frame(width: 23, height: 14)
                        Text(item.label).multilineTextAlignment(.leading)
                        Spacer(minLength: 3)
                        Text("\(count)").monospacedDigit().fontWeight(.medium)
                    }
                    .contentShape(Rectangle()).padding(.horizontal, 6).padding(.vertical, 4)
                    .background(selected ? Color.accentColor.opacity(0.15) : .clear, in: RoundedRectangle(cornerRadius: 5))
                }
                .buttonStyle(.plain)
                .accessibilityLabel("\(item.label), \(count) \(count == 1 ? "feature" : "features"), \(item.color)")
                .accessibilityAddTraits(selected ? .isSelected : [])
                .help("\(item.color) · Highlight class members")
                if selected, let members = report.members {
                    ClassMembers(ids: members[index], color: item.color)
                        .id(index)
                }
            }
        }
    }

    private func legendComparison(_ target: ThematicReport.Legend) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("\(target.page) / \(target.name)").font(.headline)
            if let error = target.error {
                Text(error).textSelection(.enabled)
            } else if target.entries.isEmpty {
                Text("This legend contains no entries for the layer.")
            } else {
                ForEach(target.entries.indices, id: \.self) { index in
                    let row = target.entries[index]
                    HStack {
                        if active == row.rule { Image(systemName: "arrow.right").foregroundStyle(Color.accentColor) }
                        if row.hidden { Image(systemName: "eye.slash").accessibilityLabel("Hidden") }
                        Text(row.label).fontWeight(active == row.rule ? .semibold : .regular)
                        if !row.source.utf8.elementsEqual(row.label.utf8) {
                            Text("From \(row.source)").foregroundStyle(.secondary)
                        }
                    }
                }
                Text("Configured entries · Check visibility at the frame scale in Layout.").font(.callout).foregroundStyle(.secondary)
            }
            if target.orphans > 0 {
                Label("\(target.orphans) manual edits need review in Layout.", systemImage: "exclamationmark.triangle")
            }
        }
    }

    @ViewBuilder private var checks: some View {
        Divider()
        let unique = Set(report.classes.map(\.color)).count
        Text("\(unique) distinct colors · \(report.classes.count) classes").font(.headline)
        if unique < report.classes.count {
            Label("Repeated class colors. Adjust the ramp in Symbols.", systemImage: "exclamationmark.triangle")
        }
        if summary.counts.contains(0) { Text("Some classes are empty. Review the breaks.") }
        if model.draft.recipe.method != "categorical" && report.classes.count < model.draft.recipe.classes {
            Text("\(model.draft.recipe.classes) classes requested · \(report.classes.count) generated")
        }
        if let previous = report.previous {
            Text("Previous range · \(previous.domain)")
            if let changed = report.membershipChanges { Text("\(changed) rows change class.") }
            else { Text("The inputs changed. Class memberships cannot be compared directly.") }
        }
    }
}

private struct ClassMembers: View {
    let ids: [Int64]
    let color: String
    @State private var offset = 0
    private let limit = 12

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Feature IDs · \(color)").fontWeight(.medium)
                Spacer()
                if ids.count > limit {
                    Text("\(offset + 1)–\(min(ids.count, offset + limit)) of \(ids.count)").monospacedDigit()
                    Button { offset = max(offset - limit, 0) } label: {
                        Image(systemName: "chevron.left").accessibilityLabel("Previous members")
                    }.disabled(offset == 0)
                    Button { offset += limit } label: {
                        Image(systemName: "chevron.right").accessibilityLabel("Next members")
                    }.disabled(offset + limit >= ids.count)
                }
            }
            if ids.isEmpty { Text("No members in this class.") }
            else {
                Text(ids.dropFirst(offset).prefix(limit).map(String.init).joined(separator: "   "))
                    .monospacedDigit().textSelection(.enabled)
                    .padding(6).frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.accentColor.opacity(0.12), in: RoundedRectangle(cornerRadius: 5))
            }
        }
    }
}
