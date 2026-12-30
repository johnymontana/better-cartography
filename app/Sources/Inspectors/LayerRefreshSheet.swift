// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

/// Board 16's refresh preview (#360, CAT-06;
/// `design/native-v0.2/boards/16-source-refresh.jpg`, `--demo refresh`),
/// presentation ported from the concept's `RefreshSheet`. Opened from the
/// layer's Source section. Compare Versions starts the preview, follows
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
    @State private var choices = [Int: String]()
    @State private var acknowledged = false
    @State private var history: CatalogRefreshHistory?
    @State private var comparing = false

    enum Phase: Equatable {
        case starting
        case inspecting(CatalogRefreshInspection)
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
        .frame(width: 610)
        .task(id: comparing) {
            if comparing { await run() } else { inspect() }
        }
        .interactiveDismissDisabled()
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
        case .inspecting(let info):
            inspection(info)
        case .running(_, let detail):
            VStack(spacing: 8) {
                ProgressView()
                Text(detail).font(.callout).foregroundStyle(.secondary)
                Text("Your current layer stays in place until you choose Apply.")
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

    private func inspection(_ info: CatalogRefreshInspection) -> some View {
        Form {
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
            if let history {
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
            if let history, !history.records.isEmpty {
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
            if info.canCompare, let destination = info.destination {
                Section("Before downloading") {
                    LabeledContent("Destination", value: destination.destinationHost)
                    LabeledContent("Sends", value: destination.sends)
                    if destination.canRevealArea { Text("Requests can reveal the map area.") }
                    LabeledContent("Saved terms", value: info.savedTerms ?? "Unknown")
                    LabeledContent("Current terms", value: info.catalogTerms ?? "Unknown")
                    if info.termsChanged == true {
                        Text("Source terms changed. Check the current licence before continuing.").foregroundStyle(.orange)
                    }
                }
            }
        }
        .formStyle(.grouped)
        .frame(height: 400)
        .textSelection(.enabled)
    }

    @ViewBuilder private func resolve(_ comparison: CatalogRefreshAnalysis) -> some View {
        if !comparison.conflicts.isEmpty {
            Section("Resolve fields · \(comparison.conflictCount) conflicts") {
                ForEach(Array(comparison.conflicts.enumerated()), id: \.offset) { index, field in
                    VStack(alignment: .leading, spacing: 6) {
                        Text("\(field.key) · \(field.column)").fontWeight(.semibold)
                        LabeledContent("Original", value: field.base ?? "Missing")
                        LabeledContent("Local", value: field.live ?? "Missing")
                        LabeledContent("Provider", value: field.candidate ?? "Missing")
                        Picker("Use", selection: Binding(
                            get: { choices[index] ?? "" },
                            set: { choices[index] = $0 }
                        )) {
                            Text("Choose…").tag("")
                            Text("Local").tag("keep_mine")
                            Text("Provider").tag("take_theirs")
                        }
                        .pickerStyle(.segmented)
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
                Toggle("I reviewed these changes", isOn: $acknowledged)
            }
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
                if let analysis = preview.analysis {
                    resolve(analysis)
                }
                Section("Records and bindings") {
                    if !preview.added.isEmpty { LabeledContent("Added IDs", value: preview.added.joined(separator: ", ")) }
                    if !preview.removed.isEmpty { LabeledContent("Removed IDs", value: preview.removed.joined(separator: ", ")) }
                    if let keys = preview.analysis?.splitKeys, !keys.isEmpty {
                        LabeledContent("Possible splits", value: keys.joined(separator: ", "))
                    }
                    ForEach(Array(preview.references.enumerated()), id: \.offset) { _, ref in
                        LabeledContent(ref.column, value: ref.where)
                    }
                    LabeledContent("Label overrides retained", value: CatalogText.count(preview.labelOverrides.kept))
                    Text("Lists show up to 50 IDs.").font(.caption).foregroundStyle(.secondary)
                }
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
                        Text(keepEdits && preview.analysis?.hasBaseline != true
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
                    if preview.analysis?.hasBaseline != true {
                        Picker("Uncertain edit history", selection: $keepEdits) {
                            Text("Keep my rows").tag(true)
                            Text("Take provider rows").tag(false)
                        }
                        .pickerStyle(.segmented)
                    }
                } header: {
                    Text("Working copy → provider")
                } footer: {
                    Text(LayerRefreshText.editsNote(preview))
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            .formStyle(.grouped)
            .frame(height: 380)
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
            if case .inspecting(let info) = phase, info.canCompare {
                Button("Compare Versions") { comparing = true }
                    .buttonStyle(.glassProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(comparing)
            } else if case .ready = phase {
                Button("Apply") { apply() }
                    .buttonStyle(.glassProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canApply)
            }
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
        if case .ready(let preview) = phase, preview.applicable {
            guard let comparison = preview.analysis else { return false }
            return comparison.approval(choices: choices, acknowledged: acknowledged) != nil
        }
        return false
    }

    // MARK: Engine

    private func inspect() {
        do {
            let engine = document.engine
            let info = try CatalogJSON.decode(CatalogRefreshInspection.self, from: engine.catalogRefreshReview(layerId: report.layerId))
            if let staged = info.staged, let json = try engine.catalogRefreshPreviewStaged() {
                let preview = try CatalogJSON.decode(CatalogRefreshPreview.self, from: json)
                if preview.layerId == info.layerId, preview.analysis?.reviewId == staged.reviewId {
                    phase = .ready(preview)
                    return
                }
            }
            if info.hasBaseline, let json = try engine.catalogRefreshHistory(layerId: report.layerId) {
                history = try CatalogJSON.decode(CatalogRefreshHistory.self, from: json)
            }
            phase = .inspecting(info)
        } catch {
            phase = .failed(CatalogText.message(error))
        }
    }

    private func run() async {
        guard !Task.isCancelled, case .inspecting(let reviewed) = phase else { return }
        let engine = document.engine
        let jobID: String
        do {
            // The queued task may start after a catalog or document change.
            let current = try CatalogJSON.decode(CatalogRefreshInspection.self, from: engine.catalogRefreshReview(layerId: report.layerId))
            guard current.canCompare, current == reviewed else {
                phase = .failed("The map or source changed. Reopen Preview Refresh to review the destination and terms.")
                return
            }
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
            let engine = document.engine
            let layerID = report.layerId
            _ = try? engine.cancelJob(jobId: jobID)
            // Completion can win between polls. Check the staged result
            // after cancelling, off the main actor in case staging holds the lock.
            Task.detached(priority: .utility) {
                guard let json = try? engine.catalogRefreshPreviewStaged(),
                      let id = CatalogRefreshPreview.cancellationTarget(in: json, jobID: jobID, layerID: layerID) else { return }
                _ = try? engine.catalogRefreshDiscard(refreshId: id)
            }
        case .ready(let preview):
            _ = try? document.engine.catalogRefreshDiscard(refreshId: preview.refreshId)
        case .inspecting:
            // Revoke a queued comparison before the sheet finishes dismissing.
            phase = .starting
        case .starting, .failed:
            break
        }
        dismiss()
    }

    private func apply() {
        guard case .ready(let preview) = phase, canApply else { return }
        let request = CatalogRefreshApplyRequest(
            refreshId: preview.refreshId, edits: keepEdits ? "keep_mine" : "take_theirs", mapping: nil,
            review: preview.analysis?.approval(choices: choices, acknowledged: acknowledged))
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
            note += "The original rows are unavailable. Edit history is uncertain, so every changed feature is listed up to the display limit."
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
