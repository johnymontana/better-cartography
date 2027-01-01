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

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                StudioHeading("Refresh · \(model.report.layerName)", isTarget: true)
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
        .onDisappear { model.close() }
    }

    private func request(_ source: CatalogDatasetDescriptor) -> some View {
        let original = model.report.snapshot
        return VStack(alignment: .leading, spacing: 9) {
            StudioHeading("Compare with \(source.providerName)")
            StudioSourceRow("In map", CatalogText.release(original.release))
            StudioSourceRow("Provider", CatalogText.release(source.release))
            Text(CatalogText.area(original.requestedArea))
            Divider()
            Label(source.network.destinationHost, systemImage: "network").fontWeight(.medium)
            Text(source.network.sends)
            if source.network.canRevealArea { Text("Requests may reveal your area.") }
            Text("Access · \(CatalogText.credential(original.credential))")
            Text("Dataset · \(source.id) · Review each update manually")
            Text("Download size and request count unknown. Provider fees unknown.")
            Text(CatalogText.licence(source.licence))
            ForEach(source.licence.restrictions, id: \.self) { Text($0) }
            Text("Compare fetches the saved area for review. Nothing is replaced until you choose Refresh Layer.")
                .foregroundStyle(.secondary)
        }.font(.callout).textSelection(.enabled)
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
            if impact.requiresDecision {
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
                Toggle("I reviewed removals and conflicts", isOn: $model.reviewed).toggleStyle(.checkbox)
            }
            Spacer()
            if case .running = model.phase {
                Button("Dismiss") { model.close(); dismiss() }.keyboardShortcut(.cancelAction)
                    .help("Continue without replacing the layer. The finished preview will be discarded.")
                Button(model.stopping ? "Stopping…" : "Stop") { model.stop() }
                    .disabled(model.stopping).keyboardShortcut(".", modifiers: .command)
            } else {
                Button("Cancel") { model.close(); dismiss() }.keyboardShortcut(.cancelAction)
                switch model.phase {
                case .request:
                    Button("Compare…") { Task { await model.compare() } }
                        .buttonStyle(.borderedProminent).disabled(model.busy || !model.current)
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
            note += "Hand edits and provider updates appear together. Keep current values preserves matched edits."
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
