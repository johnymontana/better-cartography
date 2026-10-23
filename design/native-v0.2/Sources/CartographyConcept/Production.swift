import SwiftUI

// MARK: - Preflight (#382)

struct Diagnostic: Identifiable {
    enum Severity: String { case error = "Error", warning = "Warning", note = "Note" }
    let id: String            // stable code
    let severity: Severity
    let message: String
    let target: String        // object the Locate button selects
    let targetPage: Int
    let remedy: String?       // nil: no automated repair exists (e.g. missing pixels)
}

enum Preflight {
    /// Live evaluation over the current document state. Fixes mutate state, so the
    /// finding list updates itself; nothing is silently repaired (#382).
    @MainActor static func evaluate(_ model: ConceptModel) -> [Diagnostic] {
        let layout = model.layoutState
        var out: [Diagnostic] = []
        let page = layout.pages[0]
        if page.bleedMM == 0 {
            out.append(Diagnostic(id: "BLEED-01", severity: .error,
                                  message: "Artwork reaches the trim edge of “\(page.name)” but bleed is 0 mm.",
                                  target: "main", targetPage: 0, remedy: "Set bleed to 3 mm"))
        }
        if !layout.fontFixed {
            out.append(Diagnostic(id: "FONT-01", severity: .warning,
                                  message: "Title requests “Aventa Next”, which is not installed; Helvetica is shown instead.",
                                  target: "title", targetPage: 0, remedy: "Use Helvetica Neue"))
        }
        if let note = page.items.first(where: { $0.id == "note" }), note.overset {
            out.append(Diagnostic(id: "TXT-01", severity: .warning,
                                  message: "“About This Map” has overset text; 2 lines are not visible.",
                                  target: "note", targetPage: 0, remedy: "Expand the text box"))
        }
        out.append(Diagnostic(id: "IMG-02", severity: .warning,
                              message: "Locator relief renders at 180 ppi effective; the preset asks for 300 ppi. Pixels cannot be invented — relink a finer asset or accept.",
                              target: "locator", targetPage: 0, remedy: nil))
        if !layout.spotMappedToProcess {
            out.append(Diagnostic(id: "CLR-01", severity: .warning,
                                  message: "Spot color “Reflex Blue” is not in the output intent of the PDF/X-4 preset.",
                                  target: "legend", targetPage: 0, remedy: "Map to process in this preset"))
        }
        out.append(Diagnostic(id: "ATTR-01", severity: .note,
                              message: "2 data sources require visible credit; the Attribution block on Page 1 covers them.",
                              target: "credit", targetPage: 0, remedy: nil))
        return out
    }
}

struct PreflightView: View {
    @Bindable var model: ConceptModel

    private var findings: [Diagnostic] { Preflight.evaluate(model) }

    var body: some View {
        Form {
            Section {
                LabeledContent("Profile", value: "PDF/X-4 · A2 Poster")
                LabeledContent("Scope", value: "Both pages · visible layers only")
            }
            Section {
                let errors = findings.filter { $0.severity == .error }
                let warnings = findings.filter { $0.severity == .warning }
                let accepted = warnings.filter { model.acceptedFindings.contains($0.id) }
                HStack(spacing: 16) {
                    Label("\(errors.count)", systemImage: "xmark.circle.fill").foregroundStyle(errors.isEmpty ? Color.secondary : Color.red)
                    Label("\(warnings.count - accepted.count)", systemImage: "exclamationmark.triangle.fill").foregroundStyle(warnings.count == accepted.count ? Color.secondary : Color.orange)
                    Label("\(findings.filter { $0.severity == .note }.count)", systemImage: "info.circle").foregroundStyle(Color.secondary)
                }
                .font(.callout.weight(.medium))
            } header: {
                Text("Findings")
            } footer: {
                Text("Errors block export. Warnings you accept stay in the export report.")
                    .font(.caption)
            }
            Section {
                ForEach(findings) { d in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Image(systemName: icon(d.severity))
                                .foregroundStyle(color(d.severity))
                            Text(d.id).font(.caption.monospaced().weight(.semibold))
                            if model.acceptedFindings.contains(d.id) {
                                Text("Accepted").font(.caption2.weight(.medium))
                                    .padding(.horizontal, 5).padding(.vertical, 1)
                                    .background(.secondary.opacity(0.15), in: .capsule)
                            }
                            Spacer()
                        }
                        Text(d.message).font(.callout).fixedSize(horizontal: false, vertical: true)
                        HStack {
                            Button("Locate") {
                                model.layoutState.selectedPage = d.targetPage
                                model.layoutSelection = d.target
                                model.workspace = .layout
                                model.inspectorTab = 0
                            }
                            .controlSize(.small)
                            if let remedy = d.remedy {
                                Button(remedy) { model.applyPreflightFix(d) }
                                    .controlSize(.small)
                            }
                            if d.severity == .warning && !model.acceptedFindings.contains(d.id) {
                                Spacer()
                                Button("Accept") { model.acceptedFindings.insert(d.id) }
                                    .controlSize(.small)
                            }
                        }
                    }
                    .padding(.vertical, 3)
                }
            }
        }
        .formStyle(.grouped)
    }

    private func icon(_ s: Diagnostic.Severity) -> String {
        switch s {
        case .error: "xmark.circle.fill"
        case .warning: "exclamationmark.triangle.fill"
        case .note: "info.circle"
        }
    }
    private func color(_ s: Diagnostic.Severity) -> Color {
        switch s {
        case .error: .red
        case .warning: .orange
        case .note: .secondary
        }
    }
}

// MARK: - Export (#383)

struct ExportJob {
    let preset: String
    let stages: [String]
    var stage: Int
    var fraction: Double
    var finished: Bool { stage >= stages.count }
}

struct ExportSheet: View {
    @Bindable var model: ConceptModel
    @State private var preset = "A2 Poster · PDF/X-4 (FOGRA39)"
    @State private var pages = "1–2"
    @State private var dpi = 300.0
    @State private var embedFonts = true
    @State private var outlineFonts = false

    private let presets = [
        "A2 Poster · PDF/X-4 (FOGRA39)",
        "Both pages · Multipage PDF (sRGB)",
        "PNG proof · 150 ppi",
    ]

    private var findings: [Diagnostic] { Preflight.evaluate(model) }
    private var errors: [Diagnostic] { findings.filter { $0.severity == .error } }
    private var pendingWarnings: [Diagnostic] { findings.filter { $0.severity == .warning && !model.acceptedFindings.contains($0.id) } }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 12) {
                Image(systemName: "square.and.arrow.up")
                    .font(.system(size: 18, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: 40, height: 40)
                    .background(Color.accentColor.gradient, in: .rect(cornerRadius: 9))
                VStack(alignment: .leading, spacing: 2) {
                    Text("Export").font(.title3.weight(.semibold))
                    Text("Larkspur Range · 2 pages").font(.callout).foregroundStyle(.secondary)
                }
            }

            Form {
                Section("Preset") {
                    Picker("Preset", selection: $preset) {
                        ForEach(presets, id: \.self) { Text($0).tag($0) }
                    }
                    TextField("Pages", text: $pages)
                    LabeledContent("Output profile", value: preset.contains("FOGRA39") ? "FOGRA39 · output intent embedded" : "sRGB IEC61966-2.1")
                    Stepper(value: $dpi, in: 150...600, step: 150) {
                        LabeledContent("Raster / effects", value: "\(Int(dpi)) ppi")
                    }
                    Toggle("Embed fonts (subset)", isOn: $embedFonts)
                    Toggle("Outline all text", isOn: $outlineFonts)
                    if outlineFonts {
                        Label("Outlining converts 3 text objects to paths; they stay editable in the project.", systemImage: "info.circle")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
                Section("Preflight") {
                    if errors.isEmpty {
                        Label("No errors · \(pendingWarnings.count) warnings \(pendingWarnings.isEmpty ? "accepted" : "pending")",
                              systemImage: "checkmark.circle.fill")
                            .foregroundStyle(.green)
                    } else {
                        Label("\(errors.count) error blocks export — open the Preflight tab to repair it.", systemImage: "xmark.circle.fill")
                            .foregroundStyle(.red)
                    }
                    if !pendingWarnings.isEmpty {
                        Button("Accept \(pendingWarnings.count) warnings for this export") {
                            for w in pendingWarnings { model.acceptedFindings.insert(w.id) }
                        }
                        .controlSize(.small)
                    }
                    Text("Export runs from an immutable prepared snapshot, revalidates preflight, and publishes the file atomically. A canceled or failed run never replaces an existing file.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            .formStyle(.grouped)

            HStack {
                Spacer()
                Button("Cancel") { model.showExport = false }
                    .keyboardShortcut(.cancelAction)
                Button("Export…") { model.startExport(preset: preset) }
                    .buttonStyle(.glassProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(!errors.isEmpty || model.export != nil)
            }
        }
        .padding(24)
        .frame(width: 520)
    }
}

/// Progress card while an export runs (#383 truthful stages).
struct ExportCard: View {
    @Bindable var model: ConceptModel

    var body: some View {
        if let job = model.export {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Image(systemName: "square.and.arrow.up.fill").foregroundStyle(.tint)
                    Text("Exporting").font(.subheadline.weight(.semibold))
                    Spacer()
                    Text(job.preset).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                }
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(job.stages.enumerated()), id: \.offset) { i, stage in
                        HStack(spacing: 8) {
                            Group {
                                if i < job.stage { Image(systemName: "checkmark.circle.fill").foregroundStyle(.green) }
                                else if i == job.stage { ProgressView().controlSize(.mini) }
                                else { Image(systemName: "circle").foregroundStyle(.tertiary) }
                            }
                            .frame(width: 14)
                            Text(stage).font(.callout)
                                .foregroundStyle(i <= job.stage ? .primary : .tertiary)
                        }
                    }
                }
                HStack {
                    Text("Staged beside the destination; published only when validation passes.")
                        .font(.caption).foregroundStyle(.secondary)
                    Spacer()
                    Button("Cancel") { model.cancelExport() }
                }
            }
            .padding(16)
            .frame(width: 340)
            .glassEffect(.regular, in: .rect(cornerRadius: 22))
            .transition(.move(edge: .trailing).combined(with: .opacity))
        }
    }
}

// MARK: - Freeze to art (#371)

struct FreezeSheet: View {
    @Bindable var model: ConceptModel
    @State private var keepOriginal = true

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 12) {
                Image(systemName: "snowflake")
                    .font(.system(size: 18, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: 40, height: 40)
                    .background(Color.teal.gradient, in: .rect(cornerRadius: 9))
                VStack(alignment: .leading, spacing: 2) {
                    Text("Freeze High Route to Artwork").font(.title3.weight(.semibold))
                    Text("Snapshot the live representation into editable paths").font(.callout).foregroundStyle(.secondary)
                }
            }

            Form {
                Section("Scope") {
                    LabeledContent("Layer", value: "High Route · 6 anchors")
                    LabeledContent("Scale", value: "As used on A2 Poster · 1:25 000")
                    LabeledContent("Quality", value: "Final — rebuilt from source, not the screen cache")
                }
                Section("What You Get") {
                    LabeledContent("Paths", value: "1 compound path · stroke and casing expanded? No — kept as strokes")
                    LabeledContent("Text", value: "Labels stay editable point text")
                    LabeledContent("Provenance", value: "New objects record trails.gpkg fid 112 and this snapshot")
                }
                Section("Original Layer") {
                    Picker("After freezing", selection: $keepOriginal) {
                        Text("Keep the live layer (hidden)").tag(true)
                        Text("Replace the live layer").tag(false)
                    }
                    .pickerStyle(.segmented)
                    Text("Freezing is one undoable step. Refreshing trails.gpkg later will not touch the frozen artwork; the live layer still reconciles.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            .formStyle(.grouped)
            .frame(height: 300)

            HStack {
                Spacer()
                Button("Cancel") { model.showFreeze = false }
                    .keyboardShortcut(.cancelAction)
                Button("Freeze") { model.freezeRoute(keepOriginal: keepOriginal) }
                    .buttonStyle(.glassProminent)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(24)
        .frame(width: 520)
    }
}
