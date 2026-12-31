// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

/// Board 16. Reviewing a request does not fetch or replace anything.
struct LayerRefreshSheet: View {
    @State private var model: StudioRefreshReview
    @Environment(\.dismiss) private var dismiss
    @FocusState private var heading: Bool
    @AccessibilityFocusState private var reading: Bool

    init(document: MapDocument, report: CatalogLayerSourceReport) {
        _model = State(initialValue: StudioRefreshReview(document: document, report: report))
    }

    init(model: StudioRefreshReview) { _model = State(initialValue: model) }

    private var reviewingSavedGrids: Bool {
        if case .request(let info) = model.phase { return info.raster }
        return false
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                StudioHeading("\(reviewingSavedGrids ? "Saved versions" : "Refresh") · \(model.report.layerName)", isTarget: true)
                    .focusable().focused($heading).accessibilityFocused($reading)
                Spacer()
                if case .ready(let p) = model.phase {
                    Text(LayerRefreshText.subtitle(p)).lineLimit(2)
                        .font(.callout).foregroundStyle(.secondary)
                }
            }.padding(16)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if !model.current {
                        StudioNotice(text: "This layer is locked or the map changed. Close and reopen the source.", isError: true)
                    }
                    switch model.phase {
                    case .inspecting: ProgressView("Reading saved source…")
                    case .request(let source): request(source)
                    case .running(_, let detail):
                        ProgressView(model.stopping ? "Stopping…" : detail)
                        Text("Comparing a separate copy. The current layer stays in the map.")
                    case .failed(let message): StudioNotice(text: message, isError: true)
                    case .stopped(let message): Text(message)
                    case .ready(let p): differences(p)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(16)
            }
            Divider()
            actions.padding(16)
        }.frame(width: 704, height: 416)
        .onAppear { heading = true; reading = true }
        .task { if case .inspecting = model.phase { await model.inspect() } }
        .onChange(of: model.busy) { _, busy in
            if !busy { heading = true; reading = true }
        }
        .onDisappear { model.disappeared() }
    }

    private func request(_ info: CatalogRefreshInspection) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Section("Versions · revision \(info.revision)") {
                LabeledContent("In this map", value: info.savedRelease)
                LabeledContent("Catalog listing", value: info.catalogRelease ?? "Unavailable")
                if let area = info.savedArea {
                    LabeledContent("Saved footprint", value: CatalogText.bounds(area))
                }
                if let coverage = info.catalogCoverage {
                    LabeledContent("Catalog coverage", value: CatalogText.bounds(coverage))
                }
                if let grid = info.grid {
                    LabeledContent("Saved grid", value: grid.title)
                }
                Text(info.advice).foregroundStyle(.secondary)
            }
            if let history = model.history {
                Section("Last refresh · \(history.previousRelease.id) → \(history.currentRelease.id)") {
                    LabeledContent("Geometry changes", value: CatalogText.count(history.counts.changedGeometry))
                    LabeledContent("Label overrides retained", value: CatalogText.count(history.labelOverrides.kept))
                    if !history.labelOverrides.lost.isEmpty {
                        LabeledContent("Previous labels only", value: history.labelOverrides.lost.joined(separator: ", "))
                    }
                    ForEach(Array(history.decisions.enumerated()), id: \.offset) { _, choice in
                        LabeledContent("\(choice.key) · \(choice.column)", value: choice.choice == "keep_mine" ? "Local" : "Provider")
                    }
                }
            }
            if let history = model.history, !history.records.isEmpty {
                Section("Saved geometry and labels · up to 50 records") {
                    ForEach(history.records, id: \.key) { record in
                        DisclosureGroup(record.key) {
                            LabeledContent("Previous", value: record.previousGeometry ?? "No unique geometry")
                            LabeledContent("Applied", value: record.currentGeometry ?? "No unique geometry")
                            LabeledContent("Previous label", value: record.previousLabel?.title ?? "Default")
                            LabeledContent("Applied label", value: record.currentLabel?.title ?? "Default")
                        }
                    }
                }
            }
            ForEach(info.versions, id: \.layerId) { version in
                Section("Other saved version · \(version.release)") {
                    LabeledContent("Layer", value: version.layerId)
                    if let area = version.footprint {
                        LabeledContent("Footprint", value: CatalogText.bounds(area))
                    }
                    if let grid = version.grid {
                        LabeledContent("Grid", value: grid.title)
                    }
                    if version.footprintChanged == true { Text("Footprint changed").foregroundStyle(.orange) }
                    if version.gridChanged == true { Text("Grid changed").foregroundStyle(.orange) }
                    if version.gridChanged == nil { Text("Grid compatibility unknown") }
                }
            }
            if info.canCompare, let destination = info.destination, let source = model.source {
                Divider()
                StudioHeading("Compare with \(source.providerName)")
                Text(CatalogText.area(model.report.snapshot.requestedArea))
                Text("Access · \(CatalogText.credential(model.report.snapshot.credential))")
                Text("Dataset · \(source.id) · Review each update manually")
                Text("Download size and request count unknown. Provider fees unknown.")
                Text(CatalogText.licence(source.licence))
                ForEach(source.licence.restrictions, id: \.self) { Text($0) }
                Section("Before downloading") {
                    LabeledContent("Destination", value: destination.destinationHost)
                    LabeledContent("Sends", value: destination.sends)
                    if destination.canRevealArea { Text("Requests can reveal the map area.") }
                    LabeledContent("Saved terms", value: info.savedTerms ?? "Unknown")
                    LabeledContent("Current terms", value: info.catalogTerms ?? "Unknown")
                    Text("Compare fetches the saved area for review. Nothing is replaced until you choose Refresh Layer.")
                        .foregroundStyle(.secondary)
                    if info.termsChanged == true {
                        Text("Source terms changed. Check the current licence before continuing.").foregroundStyle(.orange)
                    }
                }
            }
        }
        .font(.callout)
        .textSelection(.enabled)
    }

    @ViewBuilder private func resolve(_ comparison: CatalogRefreshAnalysis) -> some View {
        if comparison.conflictCount != UInt64(comparison.conflicts.count) {
            StudioNotice(text: "Some conflicts could not be listed. A partial review cannot be applied.", isError: true)
        }
        if !comparison.splitKeys.isEmpty {
            StudioSourceRow("Possible splits", comparison.splitKeys.joined(separator: ", "))
        }
        if !comparison.conflicts.isEmpty {
            Section("Resolve fields · \(comparison.conflictCount) conflicts") {
                ForEach(Array(comparison.conflicts.enumerated()), id: \.offset) { index, field in
                    VStack(alignment: .leading, spacing: 6) {
                        Text("\(field.key) · \(field.column)").fontWeight(.semibold)
                        Group {
                            LabeledContent("Original", value: field.base ?? "Missing")
                            LabeledContent("Local", value: field.live ?? "Missing")
                            LabeledContent("Provider", value: field.candidate ?? "Missing")
                        }
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                        Picker("Use", selection: Binding(
                            get: { model.choices[index] ?? "" },
                            set: { model.choices[index] = $0 }
                        )) {
                            Text("Choose…").tag("")
                            Text("Local").tag("keep_mine")
                            Text("Provider").tag("take_theirs")
                        }
                        .pickerStyle(.segmented)
                        .accessibilityLabel("Use value for \(field.key) · \(field.column)")
                    }
                }
            }
        }
        if !comparison.fields.isEmpty {
            Section("Changes since the original") {
                ForEach(comparison.fields, id: \.column) { field in
                    LabeledContent(field.column, value: "\(field.local) local · \(field.upstream) provider · \(field.conflicts) conflicts")
                }
                Text("Independent changes are kept together. Geometry values use shape fingerprints.")
                    .foregroundStyle(.secondary)
            }
        }
        if !comparison.warnings.isEmpty {
            Section("Check before applying") {
                ForEach(comparison.warnings, id: \.self) { warning in
                    Text(warning)
                }
                if comparison.fromLicence != comparison.toLicence {
                    LabeledContent("Saved licence", value: comparison.fromLicence.name ?? "Unknown")
                    LabeledContent("Provider licence", value: comparison.toLicence.name ?? "Unknown")
                    if let terms = comparison.toLicence.url { Text(terms).textSelection(.enabled) }
                    if let credit = comparison.toLicence.attribution { Text(credit).textSelection(.enabled) }
                    if let note = comparison.toLicence.note { Text(note) }
                    ForEach(Array(comparison.toLicence.restrictions.enumerated()), id: \.offset) { _, restriction in
                        Text(restriction)
                    }
                }
            }
        }
    }

    private func differences(_ p: CatalogRefreshPreview) -> some View {
        let impact = StudioRefreshImpact(p)
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                ForEach(LayerRefreshText.tiles(p), id: \.title) { item in
                    VStack(alignment: .leading, spacing: 3) {
                        Text(item.title).foregroundStyle(.secondary)
                        Text(item.value).font(.title2.weight(.semibold)).monospacedDigit()
                    }.frame(maxWidth: .infinity, alignment: .leading).accessibilityElement(children: .combine)
                }
            }
            if !p.blockers.isEmpty { StudioNotice(text: LayerRefreshText.blockers(p), isError: true) }
            Divider()
            StudioHeading("Feature identity · \(p.featureKey.column)")
            Text("\(p.counts.liveTotal) current · \(p.counts.candidateTotal) incoming · Ambiguous keys \(p.counts.ambiguous)")
            StudioSourceRow("Label edits", "\(impact.retainedLabels) retained · \(impact.lostLabels.count) lost")
            StudioSourceRow("Feature edits", "\(impact.retained) retained · \(impact.orphaned) orphaned · \(impact.held) ambiguous · \(impact.geometryChanged) changed paths · \(impact.previouslyHeld) previously held")
            Text(LayerRefreshText.samples(p)).font(.caption).foregroundStyle(.secondary)
            if !p.removed.isEmpty {
                if p.providerId == "overture", !p.sameRelease {
                    StudioHeading(p.datasetId == "overture.addresses" ? "Missing address IDs" : "Missing GERS IDs")
                    Text("Absent from this area in the new release. These features may have moved or been retired.")
                    DisclosureGroup("Review missing IDs (\(p.removed.count) of \(p.counts.removed))") {
                        LazyVStack(alignment: .leading) {
                            ForEach(p.removed, id: \.self) { Text($0).textSelection(.enabled) }
                        }
                    }
                } else {
                    StudioSourceRow("Removed keys", p.removed.joined(separator: ", "))
                }
            }
            if !p.added.isEmpty { StudioSourceRow("Added keys", p.added.joined(separator: ", ")) }
            if !p.ambiguous.isEmpty { StudioSourceRow("Ambiguous keys", p.ambiguous.joined(separator: ", ")) }
            Text(LayerRefreshText.editsNote(p)).foregroundStyle(.secondary)
            if let analysis = p.analysis { resolve(analysis) }
            if p.analysis?.hasBaseline != true, impact.requiresDecision {
                Picker("Matched features", selection: $model.keepEdits) {
                    Text("Keep current values").tag(true)
                    Text("Take incoming values").tag(false)
                }.pickerStyle(.segmented)
                Text(model.keepEdits
                     ? "All matched changes retain current values and geometry. Removed keys are still removed."
                     : "Incoming values and geometry replace matched changes. Edited paths on changed geometry are held for review.")
            }
            ForEach(Array(LayerRefreshText.editRows(p).enumerated()), id: \.offset) { _, row in
                StudioSourceRow(row.0, row.1)
            }
            edits(p.overrides?.kept, "Retained feature edits")
            edits(p.overrides?.previouslyHeld, "Previously held")
            edits(p.overrides?.geometryChanged, "Changed geometry")
            if p.overrides?.geometryChanged?.isEmpty == false {
                Text(model.keepEdits && p.analysis?.hasBaseline != true
                     ? "Keeping the original source geometry keeps the nodes drawn against it."
                     : "Taking changed source geometry holds the edited nodes for review. Select the feature in the attribute table and choose Edit Representation to review the held path.")
            }
            edits(p.overrides?.orphaned, "Held · missing source key")
            edits(p.overrides?.ambiguous, "Held · non-unique source key")
            Divider()
            StudioHeading("Schema · \(p.schema.crsFrom) → \(p.schema.crsTo)")
            let rows = LayerRefreshText.schemaRows(p)
            if rows.isEmpty { Text("No column changes").foregroundStyle(.secondary) }
            ForEach(Array(rows.enumerated()), id: \.offset) { _, row in StudioSourceRow(row.0, row.1) }
            ForEach(Array(p.references.enumerated()), id: \.offset) { _, reference in
                StudioSourceRow(reference.column, "\(reference.where) · \(reference.expression)")
            }
            Text("Compared with \(p.destination.destinationHost). Undo restores the prior snapshot.")
                .foregroundStyle(.secondary)
        }.font(.callout)
    }

    @ViewBuilder private func edits(_ items: [CatalogRefreshRepresentations.Edit]?, _ title: String) -> some View {
        if let items, !items.isEmpty {
            StudioHeading(title)
            ForEach(Array(items.enumerated()), id: \.offset) { _, e in StudioSourceRow(e.key, e.scopeTitle) }
        }
    }

    private var actions: some View {
        HStack {
            if case .ready(let p) = model.phase, StudioRefreshImpact(p).requiresDecision {
                Toggle("I reviewed the changes and warnings", isOn: $model.reviewed).toggleStyle(.checkbox)
            }
            Spacer()
            if case .running = model.phase {
                Button("Dismiss") { model.close(); dismiss() }.keyboardShortcut(.cancelAction)
                    .help("Continue without replacing the layer. The finished preview will be discarded.")
                Button(model.stopping ? "Stopping…" : "Stop") { model.stop() }
                    .disabled(model.stopping).keyboardShortcut(".", modifiers: .command)
            } else {
                Button(reviewingSavedGrids ? "Done" : "Cancel") { model.close(); dismiss() }.keyboardShortcut(.cancelAction)
                switch model.phase {
                case .request(let info) where info.canCompare:
                    Button("Compare…") { Task { await model.compare() } }
                        .buttonStyle(.borderedProminent).disabled(!model.canCompare)
                case .ready:
                    Button("Refresh Layer") { if model.apply() { dismiss() } }
                        .buttonStyle(.borderedProminent).disabled(!model.canApply)
                case .failed, .stopped:
                    Button("Review Request") { Task { await model.inspect() } }.disabled(!model.current || model.busy)
                default: EmptyView()
                }
            }
        }
    }
}

/// The refresh sheet's text, from the engine's preview: pure, so tests
/// check it without a view.
enum LayerRefreshText {
    enum Tone: Equatable { case added, removed, changed, neutral }

    struct Tile: Equatable {
        var title: String
        var value: String
        var tone: Tone
    }

    /// `<provider> · <from> → <to> · <area kind>` (board 16's subtitle);
    /// `(same release)` when the catalog still pins the layer's release.
    static func subtitle(_ p: CatalogRefreshPreview) -> String {
        let release = p.sameRelease
            ? "\(p.fromRelease.id) (same release)"
            : "\(p.fromRelease.id) → \(p.toRelease.id)"
        return "\(p.providerId) · \(release) · \(p.area.kind.title)"
    }

    /// Added, Removed, Changed and Unchanged, as the engine counted them.
    static func tiles(_ p: CatalogRefreshPreview) -> [Tile] {
        let c = p.counts
        return [
            Tile(title: "Added", value: c.added == 0 ? "0" : "+\(CatalogText.count(c.added))", tone: .added),
            Tile(title: "Removed", value: c.removed == 0 ? "0" : "−\(CatalogText.count(c.removed))", tone: .removed),
            Tile(title: "Changed", value: CatalogText.count(c.changed), tone: .changed),
            Tile(title: "Unchanged", value: CatalogText.count(c.unchanged), tone: .neutral),
        ]
    }

    /// One row per column that is not the same: `class` — `renamed → kind`;
    /// then the added columns, and features that cannot be matched.
    static func schemaRows(_ p: CatalogRefreshPreview) -> [(String, String)] {
        var rows: [(String, String)] = []
        for m in p.schema.mapping {
            switch m.kind {
            case "same": continue
            case "renamed": rows.append((m.from, "renamed → \(m.to ?? "?")"))
            case "type_changed": rows.append((m.from, "type \(m.dataTypeFrom) → \(m.dataTypeTo ?? "?")"))
            case "dropped": rows.append((m.from, "dropped"))
            default: rows.append((m.from, m.kind))
            }
        }
        for a in p.schema.added {
            rows.append((a.name, "added · \(a.dataType)"))
        }
        if p.counts.ambiguous > 0 {
            rows.append(("Ambiguous keys", "\(CatalogText.count(p.counts.ambiguous)) · replaced, never merged"))
        }
        if p.counts.unkeyedLive + p.counts.unkeyedCandidate > 0 {
            rows.append(("Without a key",
                         "\(CatalogText.count(p.counts.unkeyedLive)) now · \(CatalogText.count(p.counts.unkeyedCandidate)) new · replaced"))
        }
        return rows
    }

    /// One row per changed feature: its key, and what differs
    /// (`moved`, `name: Dunmore Edited → Dunmore`).
    static func editRows(_ p: CatalogRefreshPreview) -> [(String, String)] {
        p.changed.map { change in
            var parts: [String] = []
            if change.geometryChanged { parts.append("moved") }
            parts += change.attributes.map { "\($0.column): \(value($0.live)) → \(value($0.candidate))" }
            return (change.key, parts.joined(separator: " · "))
        }
    }

    static func samples(_ p: CatalogRefreshPreview) -> String {
        let c = p.counts
        return "Examples shown · \(p.added.count) of \(c.added) added, \(p.removed.count) of \(c.removed) removed, \(p.changed.count) of \(c.changed) changed, \(p.ambiguous.count) of \(c.ambiguous) ambiguous. Up to 50 per list and 10 attributes per feature. Choices apply to all matches."
    }

    static func editsNote(_ p: CatalogRefreshPreview) -> String {
        var note = "Matched by \(p.featureKey.column) only, never by name. "
        if p.edits.detection == "unknown" {
            note += "Hand edits and provider updates appear together. The original rows are unavailable, so every changed feature is listed up to the display limit."
        }
        let dropped = p.schema.mapping.filter { $0.kind == "dropped" }.map(\.from)
        if !dropped.isEmpty {
            note += " The new release has no \(dropped.joined(separator: ", ")): Refresh removes \(dropped.count == 1 ? "it" : "them") with either choice, even a column you made; Undo restores \(dropped.count == 1 ? "it" : "them")."
        }
        if !p.labelOverrides.lost.isEmpty {
            note += " Label edits of \(p.labelOverrides.lost.joined(separator: ", ")) are dropped: those features are gone or ambiguous."
        }
        return note
    }

    static func blockers(_ p: CatalogRefreshPreview) -> String {
        p.blockers.map(\.reason).joined(separator: "\n")
    }

    /// `Downloads <bytes> from <host>. The current snapshot stays in the
    /// project, so Undo restores it exactly.`
    static func footer(_ p: CatalogRefreshPreview) -> String {
        let size = p.downloadBytes.map { "≈ \(CatalogText.bytes($0))" } ?? "an unknown size"
        return "Downloads \(size) from \(p.destination.destinationHost). The current snapshot stays in the project, so Undo restores it exactly."
    }

    /// The Undo menu's name, as the engine labels the step.
    static func undoName(_ p: CatalogRefreshPreview) -> String {
        "Refresh “\(p.layerName)”"
    }

    /// The job's stage while the preview runs.
    static func progress(_ record: JobRecord) -> String {
        guard let progress = record.progress else { return "Waiting to start" }
        if progress.stage == "compare" { return "Comparing with your layer" }
        let name = NetworkJobPresentation.stageTitle(progress.stage)
        if progress.stage == "download" {
            let total = progress.total.map(NetworkJobPresentation.bytes) ?? "an unknown size"
            return "\(name) · \(progress.done.formatted(.number)) of \(total)"
        }
        return name
    }

    static func value(_ v: JSONValue) -> String {
        switch v {
        case .null: "none"
        case .string(let s): s
        case .integer(let n): n.formatted(.number)
        case .number(let n): n.formatted(.number)
        case .bool(let b): b ? "true" : "false"
        default: v.jsonText
        }
    }
}
