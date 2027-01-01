// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

// Compare up to three sources (#779), CAT-01 / CAT-01A of
// docs/design/reviews/701-catalog-review.md: "compare up to three
// candidates in a temporary detail surface using the same fields; no
// acquisition starts by selecting or comparing a card". Native concept v0.2
// has no compare state; the rows use board 14's field words (Native
// resolution, Delivered, Release, In your area, Download, Project disk) and
// its licence badge. Every value comes from `Engine.catalogCompare`.

/// The comparison sheet: one label column and one column per dataset.
@MainActor
struct CatalogCompareView: View {
    @Bindable var model: CatalogCompareModel
    var chooseBoundary: ((String) -> Void)?
    @Environment(\.dismiss) private var dismiss

    /// Keep headers and values aligned, including when macOS shows a
    /// persistent vertical scroller instead of overlaying the content.
    struct Columns {
        let inset: CGFloat = 20
        let spacing: CGFloat = 12
        let labelWidth: CGFloat = 100
        let sourceWidth: CGFloat
        let scrollHorizontally: Bool

        init(sheetWidth: CGFloat, sources: Int) {
            let count = CGFloat(max(1, sources))
            let scrollerAllowance: CGFloat = 20
            let available = sheetWidth - scrollerAllowance - 2 * inset - labelWidth - count * spacing
            let proposed = (available / count).rounded(.down)
            sourceWidth = max(180, proposed)
            scrollHorizontally = proposed < sourceWidth
        }
    }

    /// The rows of `c`, in `carto catalog compare`'s field order (title and
    /// provider are the column headers). An unknown is "Unknown · <reason>".
    static func rows(_ c: CatalogComparison) -> [(title: String, values: [String])] {
        typealias Field = (CatalogComparisonEntry) -> String
        var fields: [(String, Field)] = []
        if c.entries.contains(where: { $0.boundary != nil }) {
            fields += [
                ("Source", { $0.boundary?.source ?? "—" }),
                ("Commercial use", { entry in
                    guard let boundary = entry.boundary else { return "—" }
                    if boundary.viewpoint == .gadm {
                        for case .providerUnavailable(let reason) in entry.blockers { return reason }
                        return entry.blockers.last?.reason ?? "Review source terms"
                    }
                    return boundary.credit != nil && entry.licenceStatus == .known
                        ? "Print with the visible credit" : "Review source terms"
                }),
                ("Year represented", { $0.boundary?.referenceYear ?? "—" }),
                ("Build date", { $0.boundary?.buildDate ?? "Unknown" }),
                ("Viewpoint", { $0.boundary?.viewpoint.title ?? "—" }),
                ("Unit and parent", { entry in
                    guard let b = entry.boundary else { return "—" }
                    return "\(b.identity) · \(b.parent)"
                }),
                ("Credit", { $0.boundary?.credit ?? "Unverified" }),
            ]
        }
        fields += [
            ("Native resolution", { CatalogText.value($0.nativeResolution) }),
            ("Requested", { $0.requestedDetail ?? "Unknown · the plan states none" }),
            ("Delivered", { CatalogText.value($0.delivery) }),
            ("Observed", { CatalogText.value($0.observed) }),
            ("Release", { CatalogText.release($0.release) }),
            ("Licence", { CatalogText.licence(status: $0.licenceStatus, name: $0.licenceName, checkedOn: .some($0.licenceCheckedOn)) }),
            ("Credentials", { CatalogText.credential($0.credential) }),
            ("In your area", { CatalogText.inArea($0.estimates) }),
            ("Download", { CatalogText.estimate($0.estimates.downloadBytes, unit: CatalogText.bytes) }),
            ("Project disk", { CatalogText.estimate($0.estimates.diskBytes, unit: CatalogText.bytes) }),
            ("Requests", { CatalogText.estimate($0.estimates.requests) }),
            ("Blockers", { $0.blockers.isEmpty ? "None" : $0.blockers.map(\.reason).joined(separator: "; ") }),
        ]
        return fields.map { title, field in (title, c.entries.map(field)) }
    }

    /// The descriptor's vertical reference accompanies the same pinned
    /// release only. Other columns keep the engine's field order.
    private func displayedRows(_ comparison: CatalogComparison) -> [(title: String, values: [String])] {
        var fields = Self.rows(comparison)
        if comparison.entries.contains(where: { $0.geometry.isRaster }) {
            fields.insert(("Vertical reference", comparison.entries.map(model.verticalReference)), at: 1)
        }
        return fields
    }

    /// The frozen area and that nothing was sent.
    static func footer(_ c: CatalogComparison) -> String {
        "\(CatalogText.area(c.area)) · Descriptors cached \(CatalogText.date(c.cachedOn)) · Nothing was requested."
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 12) {
                Image(systemName: "rectangle.split.3x1")
                    .font(.system(size: 18, weight: .semibold)).foregroundStyle(.white)
                    .frame(width: 36, height: 36)
                    .background(Color.accentColor.gradient, in: .rect(cornerRadius: 8))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Compare Sources").font(.title3.weight(.semibold))
                    Text("Source specifications and estimates for one area. Comparing uses cached data.")
                        .font(.callout).foregroundStyle(.secondary)
                }
                Spacer()
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            .padding(20)
            Divider()
            GeometryReader { proxy in
                content(sheetWidth: proxy.size.width)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            }
            Divider()
            HStack(alignment: .firstTextBaseline) {
                if let c = model.comparison {
                    Label(Self.footer(c), systemImage: "lock.shield")
                        .font(.caption).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                }
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }
            .padding(.horizontal, 20).padding(.vertical, 12)
        }
        .frame(width: model.selection.count == 3 ? 770 : 664, height: 432)
        .onDisappear { if model.isComparing { model.invalidate() } }
    }

    @ViewBuilder private func content(sheetWidth: CGFloat) -> some View {
        if let c = model.comparison, !model.isComparing {
            let columns = Columns(sheetWidth: sheetWidth, sources: c.entries.count)
            ScrollView(columns.scrollHorizontally ? [.vertical, .horizontal] : .vertical) {
                Grid(alignment: .topLeading, horizontalSpacing: columns.spacing, verticalSpacing: 10) {
                    GridRow {
                        Color.clear.frame(width: 1, height: 1).gridCellUnsizedAxes([.horizontal, .vertical])
                        ForEach(c.entries, id: \.datasetId) { entry in
                            VStack(alignment: .leading) {
                                CatalogCompareColumnHeader(entry: entry)
                                if let b = entry.boundary, entry.acquirable, let chooseBoundary {
                                    Button("Choose \(b.geometry.rawValue)") {
                                        chooseBoundary(entry.datasetId)
                                        dismiss()
                                    }
                                    .accessibilityLabel("Choose \(entry.providerName) · \(b.geometry.rawValue)")
                                    .accessibilityHint("Review this source and the area before Add to Map")
                                } else if entry.boundary != nil, !entry.acquirable {
                                    Label("Cannot add", systemImage: "nosign")
                                        .font(.callout.weight(.medium))
                                }
                            }
                            .frame(width: columns.sourceWidth, alignment: .leading)
                        }
                    }
                    Divider().gridCellUnsizedAxes(.horizontal)
                    ForEach(Array(displayedRows(c).enumerated()), id: \.offset) { _, row in
                        if row.title == "In your area" {
                            Divider().gridCellUnsizedAxes(.horizontal)
                            Text("Plan estimates").font(.headline).accessibilityAddTraits(.isHeader)
                        }
                        GridRow(alignment: .firstTextBaseline) {
                            Text(row.title).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(width: columns.labelWidth, alignment: .leading)
                            ForEach(Array(row.values.enumerated()), id: \.offset) { index, value in
                                Text(value).font(.callout)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .frame(width: columns.sourceWidth, alignment: .leading)
                                    .textSelection(.enabled)
                                    .accessibilityLabel("\(row.title), \(c.entries[index].title)")
                                    .accessibilityValue(value)
                            }
                        }
                    }
                }
                .lineLimit(nil)
                .padding(columns.inset)
            }
            .accessibilityLabel("Comparison of \(c.entries.map(\.title).joined(separator: ", "))")
        } else if let error = model.error {
            ContentUnavailableView("Cannot Compare", systemImage: "exclamationmark.triangle", description: Text(error))
        } else {
            ProgressView().controlSize(.small).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

/// A column's header: the dataset, its provider and licence badge.
@MainActor
private struct CatalogCompareColumnHeader: View {
    let entry: CatalogComparisonEntry

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            CatalogDatasetIcon(geometry: entry.geometry, size: 28)
            VStack(alignment: .leading, spacing: 3) {
                Text(entry.title).font(.body.weight(.semibold))
                Text("\(entry.providerName) · \(entry.geometry.title)").font(.caption).foregroundStyle(.secondary)
                CatalogLicenceBadge(status: entry.licenceStatus, name: entry.licenceName, checkedOn: .some(entry.licenceCheckedOn))
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }
}

/// Under the results list: the datasets chosen to compare, Add to
/// Comparison (the selected result), Compare N Sources and Clear.
@MainActor
struct CatalogCompareBar: View {
    @Bindable var compare: CatalogCompareModel
    let search: CatalogSearchModel

    private func title(_ id: String) -> String {
        (search.page?.hits ?? []).first { $0.datasetId == id }?.title
            ?? search.index.first { $0.datasetId == id }?.title ?? id
    }

    private var addHelp: String {
        if !compare.canAddMore { return "Compare up to three sources" }
        guard let id = search.comparisonSource?.id else { return "Select a result to add it to the comparison" }
        return compare.selection.contains(id) ? "Already in the comparison" : "Add the selected result to the comparison"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if !compare.selection.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(compare.selection, id: \.self) { id in
                            HStack(spacing: 3) {
                                Text(title(id)).lineLimit(1)
                                Button { compare.remove(id) } label: { Image(systemName: "xmark.circle.fill") }
                                    .buttonStyle(.plain).foregroundStyle(.tertiary)
                                    .accessibilityLabel("Remove \(title(id)) from the comparison")
                            }
                            .font(.caption)
                            .padding(.horizontal, 7).padding(.vertical, 3)
                            .background(.tint.opacity(0.10), in: .capsule)
                        }
                    }
                }
            }
            HStack(spacing: 8) {
                Button("Add to Comparison") {
                    if let source = search.comparisonSource { compare.add(source.id, source: source) }
                }
                .disabled(!compare.canAddMore || (search.comparisonSource.map { compare.selection.contains($0.id) } ?? true))
                .help(addHelp)
                Spacer(minLength: 2)
                if !compare.selection.isEmpty {
                    Button("Clear comparison", systemImage: "trash") { compare.clear() }
                        .labelStyle(.iconOnly)
                        .help("Remove every source from the comparison")
                }
                Button(compare.selection.count >= 2 ? "Compare \(compare.selection.count) Sources" : "Compare") {
                    compare.compare(area: search.areaKind)
                }
                    .disabled(!compare.canCompare)
                    .help("Compare two or three sources side by side; nothing is requested")
            }
            .controlSize(.small)
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
        .background(.bar)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Comparison")
    }
}
