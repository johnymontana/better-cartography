// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

/// Board 16's refresh preview (#360, CAT-06;
/// `design/native-v0.2/boards/16-source-refresh.jpg`, `--demo refresh`),
/// presentation ported from the concept's `RefreshSheet`. Opened from the
/// layer's Source section: it starts `Engine.catalogRefreshPreview`, follows
/// the job through `Engine.jobRecord`, then lays out the engine's
/// `RefreshPreview` JSON. Refresh applies it as one Undo step,
/// “Refresh “<name>””; Cancel stops a running preview, or drops a ready
/// one (and the engine's copy of the layer's data), and changes nothing.
struct LayerRefreshSheet: View {
    let document: MapDocument
    /// The layer's source record, as the Source section read it.
    let report: CatalogLayerSourceReport

    @Environment(\.dismiss) private var dismiss

    @State private var phase: Phase = .starting
    @State private var keepEdits = true

    enum Phase: Equatable {
        case starting
        case running(jobID: String, detail: String)
        case ready(CatalogRefreshPreview)
        case failed(String)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            header
            content
            footerButtons
        }
        .padding(24)
        .frame(width: 560)
        .task { await run() }
    }

    private var header: some View {
        HStack(spacing: 12) {
            Image(systemName: "arrow.triangle.2.circlepath")
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 40, height: 40)
                .background(Color.accentColor.gradient, in: .rect(cornerRadius: 9))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text("Preview Refresh · \(report.layerName)").font(.title3.weight(.semibold))
                    .accessibilityAddTraits(.isHeader)
                if case .ready(let preview) = phase {
                    Text(LayerRefreshText.subtitle(preview))
                        .font(.callout).foregroundStyle(.secondary)
                }
            }
        }
    }

    @ViewBuilder private var content: some View {
        switch phase {
        case .starting:
            ProgressView("Starting the preview…").frame(maxWidth: .infinity, minHeight: 120)
        case .running(_, let detail):
            VStack(spacing: 8) {
                ProgressView()
                Text(detail).font(.callout).foregroundStyle(.secondary)
                Text("Nothing changes until you choose Refresh.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, minHeight: 120)
        case .failed(let message):
            Label(message, systemImage: "exclamationmark.triangle")
                .foregroundStyle(.secondary).textSelection(.enabled)
                .frame(maxWidth: .infinity, minHeight: 80, alignment: .leading)
        case .ready(let preview):
            ready(preview)
        }
    }

    private func ready(_ preview: CatalogRefreshPreview) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 10) {
                ForEach(LayerRefreshText.tiles(preview), id: \.title) { tile in
                    self.tile(tile)
                }
            }
            Form {
                Section("Schema") {
                    let rows = LayerRefreshText.schemaRows(preview)
                    if rows.isEmpty {
                        Text("No column changes").foregroundStyle(.secondary)
                    }
                    ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                        LabeledContent(row.0, value: row.1)
                    }
                }
                if preview.providerId == "overture", !preview.sameRelease, !preview.removed.isEmpty {
                    Section(preview.datasetId == "overture.addresses" ? "Missing address IDs" : "Missing GERS IDs") {
                        Text("Absent from this area in the new release. These features may have moved or been retired.")
                            .font(.caption).foregroundStyle(.secondary)
                        DisclosureGroup("Review missing IDs (\(preview.removed.count) of \(preview.counts.removed))") {
                            LazyVStack(alignment: .leading) {
                                ForEach(preview.removed, id: \.self) { Text($0).textSelection(.enabled) }
                            }
                        }
                    }
                }
                if let edits = preview.overrides?.geometryChanged, !edits.isEmpty {
                    Section {
                        ForEach(Array(edits.enumerated()), id: \.offset) { _, edit in
                            LabeledContent(edit.key, value: edit.scopeTitle)
                        }
                    } header: {
                        Text("Edited geometry with a changed source")
                    } footer: {
                        Text(keepEdits
                             ? "Keeping the original source geometry keeps the nodes drawn against it."
                             : "Taking changed source geometry holds the edited nodes for review. Select the feature in the attribute table and choose Edit Representation to review the held path.")
                    }
                }
                heldRows(preview.overrides?.orphaned, title: "Held edits · source key missing")
                heldRows(preview.overrides?.ambiguous, title: "Held edits · source key no longer unique")
                Section {
                    let rows = LayerRefreshText.editRows(preview)
                    if rows.isEmpty {
                        Text("No feature you have differs from the new release")
                            .foregroundStyle(.secondary)
                    }
                    ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                        LabeledContent(row.0) {
                            Text(row.1).multilineTextAlignment(.trailing).textSelection(.enabled)
                        }
                    }
                    Picker("When both changed", selection: $keepEdits) {
                        Text("Keep my edits").tag(true)
                        Text("Take new values").tag(false)
                    }
                    .pickerStyle(.segmented)
                } header: {
                    Text("Your edits")
                } footer: {
                    Text(LayerRefreshText.editsNote(preview))
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            .formStyle(.grouped)
            .frame(height: 300)
            if !preview.blockers.isEmpty {
                Label(LayerRefreshText.blockers(preview), systemImage: "exclamationmark.octagon")
                    .foregroundStyle(.red).font(.callout)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Label(LayerRefreshText.footer(preview), systemImage: "info.circle")
                .font(.caption).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func tile(_ tile: LayerRefreshText.Tile) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(tile.title).font(.caption).foregroundStyle(.secondary)
            Text(tile.value).font(.title2.weight(.semibold)).monospacedDigit()
                .foregroundStyle(color(tile.tone))
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.background.secondary, in: .rect(cornerRadius: 10))
        .accessibilityElement(children: .combine)
    }

    private func color(_ tone: LayerRefreshText.Tone) -> Color {
        switch tone {
        case .added: .green
        case .removed: .red
        case .changed: .orange
        case .neutral: .secondary
        }
    }

    private var footerButtons: some View {
        HStack {
            Spacer()
            Button("Cancel") { cancel() }
                .keyboardShortcut(.cancelAction)
            Button("Refresh") { apply() }
                .buttonStyle(.glassProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(!canApply)
        }
    }

    @ViewBuilder private func heldRows(_ edits: [CatalogRefreshRepresentations.Edit]?, title: String) -> some View {
        if let edits, !edits.isEmpty {
            Section(title) {
                ForEach(Array(edits.enumerated()), id: \.offset) { _, edit in
                    LabeledContent(edit.key, value: edit.scopeTitle)
                }
            }
        }
    }

    private var canApply: Bool {
        if case .ready(let preview) = phase { return preview.applicable }
        return false
    }

    // MARK: Engine

    private func run() async {
        let engine = document.engine
        let jobID: String
        do {
            jobID = try engine.catalogRefreshPreview(layerId: report.layerId, idempotencyKey: nil)
        } catch {
            phase = .failed(CatalogText.message(error))
            return
        }
        document.studioActivity.remember(.source(report.layerId), for: jobID)
        document.catalogJobs.attach()
        phase = .running(jobID: jobID, detail: "Starting")
        while !Task.isCancelled {
            guard let record = engine.jobRecord(jobId: jobID) else {
                phase = .failed("The preview job was not found.")
                return
            }
            switch record.state {
            case .queued, .running, .cancelling:
                phase = .running(jobID: jobID, detail: LayerRefreshText.progress(record))
            case .completed:
                guard let json = record.resultJson else {
                    phase = .failed("The preview has no result.")
                    return
                }
                do {
                    phase = .ready(try CatalogJSON.decode(CatalogRefreshPreview.self, from: json))
                } catch {
                    phase = .failed(CatalogText.message(error))
                }
                return
            case .cancelled:
                phase = .failed("Cancelled · nothing changed")
                return
            case .failed, .unknownEffect:
                phase = .failed(record.diagnostic ?? "The preview failed · nothing changed")
                return
            }
            try? await Task.sleep(for: .milliseconds(150))
        }
    }

    private func cancel() {
        switch phase {
        case .running(let jobID, _):
            _ = try? document.engine.cancelJob(jobId: jobID)
        case .ready(let preview):
            _ = try? document.engine.catalogRefreshDiscard(refreshId: preview.refreshId)
        case .starting, .failed:
            break
        }
        dismiss()
    }

    private func apply() {
        guard case .ready(let preview) = phase else { return }
        let request = CatalogRefreshApplyRequest(
            refreshId: preview.refreshId, edits: keepEdits ? "keep_mine" : "take_theirs", mapping: nil)
        let applied = document.performEngineEdit(LayerRefreshText.undoName(preview), changesSchema: true) { engine in
            _ = try engine.catalogRefreshApply(requestJson: try CatalogJSON.encodeText(request))
            return true
        }
        if applied { dismiss() }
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

    /// Why every changed feature is listed, and what is lost of the label
    /// overrides.
    static func editsNote(_ p: CatalogRefreshPreview) -> String {
        var note = "Matched by \(p.featureKey.column) only, never by name. "
        if p.edits.detection == "unknown" {
            note += "Hand edits cannot be told from provider updates in this build, so every changed feature is listed; Keep my edits keeps your values for all of them."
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
