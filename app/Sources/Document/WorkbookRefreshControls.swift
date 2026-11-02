// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct WorkbookRefreshControls: View {
    let model: LocalIntakeModel
    @State private var sources: [SavedJoinTable.Record] = []
    @State private var sourceID = ""
    @State private var keys: [String] = []
    @State private var review: Report?
    @State private var handle: ReviewedWorkbookRefresh?
    @State private var control: TerrainOperationControl?
    @State private var token = UUID()
    @State private var message: String?

    struct Report: Decodable {
        struct Output: Decodable {
            struct Counts: Decodable {
                let added, removed, changed, unchanged: UInt64
                let added_examples, removed_examples, changed_examples: [String]
            }
            let name, key: String
            let changed_types, conflicts: [String]
            let changes: Counts
        }
        let digest, original_snapshot, incoming_snapshot: String
        let outputs: [Output]
    }

    private var selected: SavedJoinTable.Record? { sources.first { $0.id == sourceID } }
    private var canApply: Bool { handle != nil && review?.outputs.allSatisfy { $0.conflicts.isEmpty } == true }

    var body: some View {
        Group {
            if !sources.isEmpty {
                DisclosureGroup("Refresh a saved workbook or delimited source") {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Choose the incoming source above. Refresh reuses the saved worksheet, header, coordinates and field policies.").font(.caption)
                        Picker("Saved source", selection: $sourceID) {
                            ForEach(sources, id: \.id) { Text($0.name).tag($0.id) }
                        }
                        if let selected, keys.count == selected.outputs.count {
                            ForEach(selected.outputs.indices, id: \.self) { i in
                                let output = selected.outputs[i]
                                Picker("Match \(output.name) by", selection: Binding(get: { keys[i] }, set: { keys[i] = $0 })) {
                                    ForEach(output.storage.fields ?? [], id: \.name) { Text($0.name).tag($0.name) }
                                }
                            }
                        }
                        HStack {
                            Button("Compare Revisions") { compare() }
                                .disabled(model.input == nil || keys.isEmpty || keys.contains("") || control != nil || model.working)
                            if control != nil { Button("Stop Refresh") { clear() } }
                            Button("Apply Refresh") { apply() }.disabled(!canApply || model.working)
                        }
                        if let review {
                            Text("Source SHA-256: \(review.original_snapshot) → \(review.incoming_snapshot)").font(.caption).textSelection(.enabled)
                            ForEach(review.outputs.indices, id: \.self) { index in
                                let output = review.outputs[index]
                                let change = output.changes
                                Text("\(output.name) · \(output.key)").bold()
                                Text("\(change.added) added · \(change.removed) removed · \(change.changed) changed · \(change.unchanged) unchanged")
                                let examples = [("Added", change.added_examples), ("Removed", change.removed_examples), ("Changed", change.changed_examples)]
                                ForEach(examples.indices, id: \.self) { i in
                                    if !examples[i].1.isEmpty { Text(examples[i].0 + ": " + examples[i].1.joined(separator: ", ")).font(.caption) }
                                }
                                ForEach(output.changed_types, id: \.self) { Text($0) }
                                ForEach(output.conflicts, id: \.self) { Text($0).foregroundStyle(.orange) }
                            }
                        }
                        if let message { Text(message).textSelection(.enabled) }
                    }
                }
            }
        }
        .task {
            do {
                let records = try model.document.engine.localIntakeRecords()
                sources = try JSONDecoder().decode([SavedJoinTable.Record].self, from: Data(records.utf8)).filter {
                    !$0.outputs.isEmpty && $0.outputs.allSatisfy { $0.storage.kind == "table" && $0.storage.read_policy != nil }
                }
                sourceID = sources.first?.id ?? ""
                selectKeys()
            } catch { message = tableErrorMessage(error) }
        }
        .onChange(of: sourceID) { selectKeys(); clear() }
        .onChange(of: keys) { clear() }
        .onChange(of: model.input) { clear() }
        .onChange(of: model.scratch) { clear() }
        .onChange(of: model.document.state.revision) { clear() }
        .onDisappear { clear() }
    }

    private func selectKeys() {
        keys = selected?.outputs.map { output in
            let names = output.storage.fields?.map(\.name) ?? []
            return names.first { ["site_id", "id", "key"].contains($0.lowercased()) } ?? names.first ?? ""
        } ?? []
    }
    private func clear() {
        token = UUID()
        control?.cancel()
        control = nil
        handle = nil
        review = nil
        message = nil
    }
    private func compare() {
        guard let input = model.input else { return }
        clear()
        let current = token
        let engine = model.document.engine
        let scratch = model.scratch?.path
        do {
            let args: [String: Any] = ["intake_id": sourceID, "revision": engine.revision(), "keys": keys]
            let json = String(decoding: try JSONSerialization.data(withJSONObject: args), as: UTF8.self)
            let cancellation = try TerrainOperationControl()
            control = cancellation
            Task {
                do {
                    let prepared = try await Task.detached {
                        try engine.previewWorkbookRefresh(requestJson: json, path: input.path, scratchDirectory: scratch, control: cancellation)
                    }.value
                    guard token == current else { return }
                    review = try JSONDecoder().decode(Report.self, from: Data(prepared.reportJson().utf8))
                    handle = prepared
                } catch {
                    guard token == current else { return }
                    message = tableErrorMessage(error)
                }
                control = nil
            }
        } catch { message = tableErrorMessage(error) }
    }
    private func apply() {
        guard let handle, let review else { return }
        let changed = model.document.performScopedEngineEdit("Refresh Table Source", changesSchema: true, expectedHistory: model.owner,
                                                             onError: { message = tableErrorMessage($0) }) { engine, admission in
            _ = try engine.applyWorkbookRefreshNative(admission: admission, reviewed: handle, digest: review.digest)
            return true
        }
        self.handle = nil
        if changed { model.status = "Refreshed the reviewed table source. Undo restores its previous rows and source metadata." }
    }
}
