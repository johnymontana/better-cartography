// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Observation
import SwiftUI

/// Codable mirrors for presentation. Rust resolves page ranges, the press
/// profile, findings, warning receipts and the actual resource fingerprints.
struct PagePrintSettings: Codable, Sendable {
    struct Pages: Codable, Sendable {
        var type: String
        var page_ids: [String]?
    }
    struct Profile: Codable, Sendable { var type: String; var reference: String? }
    var format: String
    var pdfx: String?
    var profile: Profile?
    var dpi: Double?
    var fonts: String?
    var bleed: Bool
    var pages: Pages
    var svg_unit: String?
}
struct PageNamedPrintSettings: Decodable, Identifiable, Sendable {
    var id: String { name }
    let name: String
    let stored: Bool
    let preset: PagePrintSettings
    var title: String {
        let format = preset.pdfx == "x4" ? "PDF/X-4" : preset.format.uppercased()
        return "\(name) · \(format)"
    }
}
struct PagePrintReport: Decodable, Sendable {
    let settings: PageNamedPrintSettings
    let page_ids: [String]
    let preflight: PrintPreflightReport
    let warning_evidence_sha256: [String?]
    func isAccepted(_ index: Int) -> Bool {
        guard preflight.findings.indices.contains(index), warning_evidence_sha256.indices.contains(index),
              let digest = warning_evidence_sha256[index] else { return false }
        let finding = preflight.findings[index]
        return preflight.accepted.contains { $0.code == finding.code && $0.target == finding.target && $0.evidence_sha256 == digest }
    }
    var gate: String? {
        if let error = preflight.findings.first(where: { $0.severity == "error" }) {
            return "\(error.code) · Correct this error before exporting."
        }
        if let (_, warning) = preflight.findings.enumerated().first(where: { $0.element.severity == "warning" && !isAccepted($0.offset) }) {
            return "\(warning.code) · Review and accept this warning before exporting."
        }
        return nil
    }
}
struct PagePrintKey: Equatable {
    let preset: String?
    let choices: PageExportChoices
    let documentRevision: UInt64
    let pageGeneration: Int
}

@MainActor @Observable
final class PagePrintReview {
    let engine: Engine
    let owner: DocumentLifecycleControl
    weak var document: MapDocument?
    var names: [PageNamedPrintSettings] = []
    var selected: String?
    var saveName = ""
    private(set) var raw: String?
    private(set) var reviewedDraft: String?
    private(set) var report: PagePrintReport?
    private(set) var key: PagePrintKey?
    private(set) var error: String?
    private(set) var loading = false
    private var requestID = UUID()

    init(engine: Engine) {
        self.engine = engine
        owner = engine.documentLifecycleControl()
    }

    func reloadNames() {
        do {
            let json = try engine.exportPresetList(owner: owner)
            names = try JSONDecoder().decode([PageNamedPrintSettings].self, from: Data(json.utf8))
        } catch { self.error = ExportRunner.message(of: error) }
    }
    func current(_ choices: PageExportChoices) -> PagePrintKey {
        // Linked artwork observations can change preflight at the same revision.
        let revision = document.map { UInt64(clamping: $0.state.revision) } ?? engine.revision()
        return PagePrintKey(preset: selected, choices: choices, documentRevision: revision,
                            pageGeneration: document?.state.pageGeneration ?? 0)
    }
    var chosen: PageNamedPrintSettings? { names.first { $0.name == selected } }

    nonisolated static func customSettings(_ choices: PageExportChoices, engine: Engine) throws -> PagePrintSettings {
        let ids = try engine.resolvePageRange(pages: choices.pages)
        guard !ids.isEmpty else { throw EngineError.Failed(message: "The document has no pages to export.") }
        guard choices.format == .pdf || ids.count == 1 else { throw EngineError.Failed(message: PageExportRunner.onePagePerFile) }
        let all = choices.format == .pdf && choices.pages.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "all"
        let pdf = choices.format == .pdf
        let x4 = pdf && choices.pdfx
        return PagePrintSettings(format: choices.format.rawValue, pdfx: x4 ? "x4" : nil,
                                 profile: x4 ? .init(type: choices.profile, reference: choices.profile == "named" ? choices.icc : nil) : nil,
                                 dpi: (pdf || choices.format == .png) ? choices.dpi : nil,
                                 fonts: pdf ? choices.fonts : nil, bleed: choices.includeBleed,
                                 pages: .init(type: all ? "all" : "selected", page_ids: all ? nil : ids),
                                 svg_unit: choices.format == .svg ? choices.svgUnit.rawValue : nil)
    }

    func draftJSON(_ choices: PageExportChoices) throws -> String? {
        guard selected == nil else { return nil }
        return String(decoding: try JSONEncoder().encode(Self.customSettings(choices, engine: engine)), as: UTF8.self)
    }

    func read(_ wanted: PagePrintKey) async {
        // Coalesce typing in the settings fields. An obsolete result never
        // overwrites newer selections, even if the previous compile was slow.
        let id = UUID(); requestID = id
        raw = nil; reviewedDraft = nil; report = nil; key = nil; error = nil; loading = true
        defer { if requestID == id { loading = false } }
        do {
            try await Task.sleep(for: .milliseconds(120))
            let engine = self.engine, owner = self.owner
            let inspections = document?.printInspections
            inspections?.begin()
            defer { inspections?.finish() }
            let started = PageExportTiming.start("Inspect print settings")
            defer { PageExportTiming.end("Inspect print settings", started) }
            let options = try await Task.detached(priority: .userInitiated) {
                let json = try engine.exportPresetList(owner: owner)
                return try JSONDecoder().decode([PageNamedPrintSettings].self, from: Data(json.utf8))
            }.value
            guard !Task.isCancelled, requestID == id, wanted == current(wanted.choices), !owner.isClosed() else { return }
            names = options
            let (json, shown, draft) = try await Task.detached(priority: .userInitiated) {
                let draft: String?
                if wanted.preset == nil {
                    let settings = try Self.customSettings(wanted.choices, engine: engine)
                    draft = String(decoding: try JSONEncoder().encode(settings), as: UTF8.self)
                } else { draft = nil }
                let json = try engine.inspectPrintPreset(owner: owner, name: wanted.preset ?? "", draftJson: draft)
                let report = try JSONDecoder().decode(PagePrintReport.self, from: Data(json.utf8))
                guard wanted.documentRevision == report.preflight.revision, engine.revision() == report.preflight.revision else {
                    throw EngineError.Failed(message: "The document changed. Refresh this review.")
                }
                return (json, report, draft)
            }.value
            guard !Task.isCancelled, requestID == id, wanted == current(wanted.choices), !owner.isClosed() else { return }
            raw = json
            reviewedDraft = draft
            report = shown
            key = wanted
        } catch { if !Task.isCancelled, requestID == id { self.error = ExportRunner.message(of: error) } }
    }

    func accept(_ row: Int, at wanted: PagePrintKey) {
        guard wanted == key, wanted == current(wanted.choices), let raw else { return }
        do {
            let next = try engine.acceptPrintWarning(owner: owner, reviewJson: raw, row: UInt32(row))
            report = try JSONDecoder().decode(PagePrintReport.self, from: Data(next.utf8)); self.raw = next; error = nil
        } catch { self.error = ExportRunner.message(of: error) }
    }
    func apply(_ row: Int, _ choice: Int, at wanted: PagePrintKey) async {
        guard wanted == key, wanted == current(wanted.choices),
              let document, let raw, let report, !document.hasRegisteredDrafts,
              report.preflight.findings.indices.contains(row), report.preflight.findings[row].remedies.indices.contains(choice)
        else { return }
        let engine = self.engine, owner = self.owner
        do {
            let remedy = try await Task.detached(priority: .userInitiated) {
                try engine.preparePrintRemedy(owner: owner, reviewJson: raw, row: UInt32(row), choice: UInt32(choice))
            }.value
            guard self.raw == raw, wanted == key, wanted == current(wanted.choices),
                  !document.hasRegisteredDrafts else { return }
            let label = report.preflight.findings[row].remedies[choice].title
            document.performScopedEngineEdit(label, expectedHistory: owner, onError: { self.error = ExportRunner.message(of: $0) }) { engine, admission in
                try engine.preflightApplyRemedy(admission: admission, remedy: remedy)
            }
        } catch { self.error = ExportRunner.message(of: error) }
    }
    func save(remove: Bool = false, at wanted: PagePrintKey) {
        guard wanted == current(wanted.choices), let document else { return }
        let name = remove ? (selected ?? "") : saveName
        guard !name.isEmpty else { return }
        do {
            let spec: String?
            if remove {
                guard chosen?.stored == true else { return }
                spec = nil
            } else {
                guard wanted == key, let report else { return }
                spec = String(decoding: try JSONEncoder().encode(report.settings.preset), as: UTF8.self)
            }
            error = nil
            let edited = document.performScopedEngineEdit(remove ? "Remove Export Preset" : "Save Export Preset",
                                                           expectedHistory: owner, onError: { self.error = ExportRunner.message(of: $0) }) { engine, admission in
                try engine.setExportPreset(admission: admission, expectedRevision: wanted.documentRevision, name: name, presetJson: spec)
            }
            guard edited else { return }
            reloadNames()
            if error == nil { selected = remove ? nil : name; saveName = "" }
        } catch { self.error = ExportRunner.message(of: error) }
    }
}

struct PrintDeliveryPanel: View {
    @Bindable var runner: PageExportRunner
    private var review: PagePrintReview { runner.review }
    private var key: PagePrintKey { review.current(runner.choices) }
    var body: some View {
        @Bindable var review = runner.review
        VStack(alignment: .leading, spacing: 7) {
            Picker("Preset", selection: $review.selected) {
                Text("Custom settings").tag(String?.none)
                ForEach(review.names) { Text($0.title).tag(Optional($0.name)) }
            }
            if let stored = review.chosen {
                HStack {
                    Text(stored.stored ? "Saved in this document" : "Built-in preset").foregroundStyle(.secondary)
                    Spacer()
                    Button("Edit a copy") { runner.editCopy(stored.preset) }
                    if stored.stored { Button("Remove") { review.save(remove: true, at: key) } }
                }
                PageDeliverySummary(settings: stored.preset, names: runner.pageNames, reviewed: review.key == key ? review.report : nil)
            } else {
                PageExportForm(runner: runner)
                if runner.usesGeographicExport {
                    if runner.loadingFrames {
                        ProgressView("Checking map frames…").controlSize(.small)
                    } else if let problem = runner.frameProblem {
                        Text(problem).foregroundStyle(.red)
                        Button("Retry frames") { Task { await runner.loadGeometry() } }
                    } else if !runner.frameTargets.contains(where: \.visible) {
                        Text("Show a map frame on the page or choose a visual format without a world file.")
                    }
                }
            }
            if !runner.usesGeographicExport {
                DisclosureGroup("Save these settings as a preset") {
                    HStack {
                        TextField("Preset name", text: $review.saveName)
                        Button("Save") { review.save(at: key) }
                            .disabled(review.saveName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || key != review.key)
                    }
                }
                Divider()
                HStack {
                    Text("Preflight").font(.headline)
                    Spacer()
                    Button("Refresh") { Task { await review.read(key) } }.disabled(review.loading)
                }
                if review.loading { ProgressView("Checking pages and resources…").controlSize(.small) }
                if let reason = review.report?.gate, review.key == key {
                    Label(reason, systemImage: "exclamationmark.triangle").fixedSize(horizontal: false, vertical: true)
                }
                if let error = review.error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
                if let report = review.report, review.key == key {
                    Text("\(report.page_ids.count) page(s) · revision \(report.preflight.revision)").foregroundStyle(.secondary)
                    if report.preflight.hasTerrain { TerrainPreflightSummary() }
                    if report.preflight.findings.isEmpty { Text("No preflight findings.") }
                    Group {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(Array(report.preflight.findings.enumerated()), id: \.offset) { index, finding in
                                VStack(alignment: .leading, spacing: 3) {
                                    Text("\(finding.code) · \(finding.severity.capitalized)").bold()
                                    Text(finding.message).fixedSize(horizontal: false, vertical: true)
                                    if finding.code == "BLEED-01" && finding.evidence["reason"]?.stringValue == "preset_excludes_bleed" {
                                        Button("Include bleed in an editable copy") {
                                            runner.editCopy(report.settings.preset)
                                            runner.choices.includeBleed = true
                                        }
                                    }
                                    if finding.severity == "warning" {
                                        if report.isAccepted(index) { Label("Accepted", systemImage: "checkmark") }
                                        else { Button("Accept warning") { review.accept(index, at: key) } }
                                    }
                                    ForEach(Array(finding.remedies.enumerated()), id: \.offset) { j, remedy in
                                        Button(remedy.title) { Task { await review.apply(index, j, at: key) } }
                                    }
                                }.frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                    }
                }
                Text("The export and its JSON manifest are saved together.").foregroundStyle(.secondary)
            }
        }.font(.callout)
        .task(id: key) {
            if !runner.usesGeographicExport, review.key != key || review.raw == nil {
                await review.read(key)
            }
        }
    }
}
