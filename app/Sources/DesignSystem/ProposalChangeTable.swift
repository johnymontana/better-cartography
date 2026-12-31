// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

enum CartoComparison: String, CaseIterable {
    case before, after
}

struct CartoProposalChange: Identifiable, Equatable {
    let id: String
    let label: String
    let before: String
    let after: String
    let beforeSwatch: Color?
    let afterSwatch: Color?

    init(id: String, label: String, before: String, after: String,
         beforeSwatch: Color? = nil, afterSwatch: Color? = nil) {
        self.id = id
        self.label = label
        self.before = before
        self.after = after
        self.beforeSwatch = beforeSwatch
        self.afterSwatch = afterSwatch
    }
}

/// Board 01 / COLLAB-002–003. Values are already formatted by the owner.
@MainActor
struct CartoProposalChangeTable: View {
    private let changes: [CartoProposalChange]
    private let tableLabel: String
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.cartoAccessibilityPreview) private var preview

    init(changes: [CartoProposalChange], tableLabel: String = "Proposed changes") {
        self.tableLabel = tableLabel
        self.changes = changes
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if changes.isEmpty {
                Text("No changes").foregroundStyle(.secondary)
            }
            ForEach(changes) { change in
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(change.label)
                        Spacer(minLength: 8)
                        values(change)
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        Text(change.label)
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            values(change)
                        }
                    }
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(change.label)
                .accessibilityValue("Before: \(change.before). After: \(change.after).")
            }
        }
        .font(.callout)
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.background.opacity(contrast == .increased || preview.increasedContrast ? 1 : 0.35),
                    in: RoundedRectangle(cornerRadius: 12))
        .overlay {
            if contrast == .increased || preview.increasedContrast {
                RoundedRectangle(cornerRadius: 12).stroke(.primary.opacity(0.5))
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(tableLabel)
    }

    @ViewBuilder
    private func values(_ change: CartoProposalChange) -> some View {
        value(change.before, swatch: change.beforeSwatch).foregroundStyle(.secondary)
        Image(systemName: "arrow.right").font(.caption2)
            .foregroundStyle(.secondary).accessibilityHidden(true)
        value(change.after, swatch: change.afterSwatch).fontWeight(.semibold)
    }

    @ViewBuilder
    private func value(_ text: String, swatch: Color?) -> some View {
        if let swatch {
            RoundedRectangle(cornerRadius: 4).fill(swatch)
                .frame(width: 22, height: 14)
                .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(.primary.opacity(0.5)))
                .accessibilityLabel(text)
        } else {
            Text(text).monospacedDigit().fixedSize(horizontal: false, vertical: true)
        }
    }
}

@MainActor
struct CartoBeforeAfterControl: View {
    @Binding private var selection: CartoComparison
    private let isEnabled: Bool

    init(selection: Binding<CartoComparison>, isEnabled: Bool = true) {
        _selection = selection
        self.isEnabled = isEnabled
    }

    var body: some View {
        Picker("Compare proposal on map", selection: $selection) {
            Text("Before").tag(CartoComparison.before)
            Text("After").tag(CartoComparison.after)
        }
        .pickerStyle(.segmented)
        .labelsHidden()
        .disabled(!isEnabled)
        .help("Compare on the map")
    }
}
