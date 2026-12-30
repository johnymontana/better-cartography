// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// Layout › Export… (#901, board 23): format, pages, raster or effect
/// resolution, bleed and SVG units, then the run's stages and result.
/// `PageExportRunner` does the work; the engine resolves the page range.
struct PageExportSheet: View {
    @Bindable var runner: PageExportRunner

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            header
            switch runner.phase {
            case let .editing(message):
                if runner.checkingDestination {
                    running(status: runner.cancellingCheck ? "Finishing source check…" : "Checking linked sources…",
                            fraction: nil, cancellable: !runner.cancellingCheck)
                } else {
                    ScrollView {
                        if let message { TerrainDiagnosticsView(messages: [message], maximumHeight: 140) }
                        PrintDeliveryPanel(runner: runner).padding(.trailing, 8)
                    }.frame(height: runner.formHeight)
                    editingButtons
                }
            case let .running(status, fraction, cancellable):
                running(status: status, fraction: fraction, cancellable: cancellable)
            case let .finished(files, warnings):
                if let footprint = runner.rasterFootprint {
                    Text(footprint).font(.caption).textSelection(.enabled)
                }
                ExportResultView(files: files, warnings: warnings,
                                 exportAgain: { runner.exportAgain() }, done: { runner.done() })
            }
        }
        .padding(24)
        .frame(width: 520)
        .background(PageExportFirstFrame(runner: runner))
        .task { await runner.loadGeometry() }
        .onDisappear { runner.dismissed() }
    }

    private var header: some View {
        HStack(spacing: 12) {
            Image(systemName: "square.and.arrow.up")
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 40, height: 40)
                .background(Color.accentColor.gradient, in: .rect(cornerRadius: 9))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text("Export Pages").font(.title3.weight(.semibold))
                Text(runner.documentName + (runner.pageCount.map { $0 == 1 ? " · 1 page" : " · \($0) pages" } ?? ""))
                    .font(.callout).foregroundStyle(.secondary)
            }
        }
    }

    private var editingButtons: some View {
        HStack {
            Spacer()
            Button("Cancel", role: .cancel) { runner.done() }
                .keyboardShortcut(.cancelAction)
            Button("Export…") { runner.chooseDestinationAndExport() }
                .keyboardShortcut(.defaultAction)
                .disabled(!runner.canExport)
        }
    }

    private func running(status: String, fraction: Double?, cancellable: Bool) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if let fraction {
                ProgressView(value: fraction)
            } else {
                ProgressView().progressViewStyle(.linear)
            }
            Text(status).font(.callout).foregroundStyle(.secondary).monospacedDigit()
            Text("Staged beside the destination; published only when complete.")
                .font(.caption).foregroundStyle(.secondary)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { runner.cancel() }
                    .keyboardShortcut(.cancelAction)
                    .disabled(!cancellable)
                    .help("Cancel is checked between PDF effect tiles, between output steps and before publishing. An existing destination is preserved.")
            }
        }
    }
}

/// The choices of the current format; rows that do not apply to it are
/// left out.
struct PageExportForm: View {
    @Bindable var runner: PageExportRunner

    private var format: PageExportFormat { runner.choices.format }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Form {
                Picker("Format", selection: $runner.choices.format) {
                    ForEach(PageExportFormat.allCases, id: \.self) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
                if runner.choices.isRaster {
                    Picker("Artwork", selection: $runner.choices.frameID) {
                        Text("Complete page").tag(Optional<String>.none)
                        ForEach(runner.frameTargets.filter(\.visible)) { frame in
                            Text("\(frame.page_name) · \(frame.frame_name)").tag(Optional(frame.frame_id))
                        }
                    }
                    .accessibilityIdentifier("page-export-frame")
                    Toggle("Write world and projection files", isOn: $runner.choices.worldFile)
                        .help("PNG also includes GDAL auxiliary metadata so GIS reads its coordinate system and rotation.")
                }
                if !runner.choices.isRaster || runner.choices.frameID == nil {
                    TextField("Pages", text: $runner.choices.pages)
                        .help("1-2, 3,1, page ids or all")
                        .accessibilityIdentifier("page-export-pages")
                }
                if runner.choices.isRaster || format == .pdf {
                    resolution
                }
                if format == .pdf {
                    Text("This resolution applies to PDF effects. Terrain is sampled separately at up to \(PageExportRunner.pdfImageDPI) ppi.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                if format == .pdf {
                    Toggle("PDF/X-4", isOn: $runner.choices.pdfx)
                    if runner.choices.pdfx {
                        Picker("Press profile", selection: $runner.choices.profile) {
                            Text("Document CMYK").tag("document_cmyk")
                            Text("Require FOGRA39").tag("fogra39")
                            Text("Named ICC").tag("named")
                        }
                        if runner.choices.profile == "named" { TextField("Profile reference", text: $runner.choices.icc) }
                    }
                    Picker("Fonts", selection: $runner.choices.fonts) {
                        Text("Embed").tag("embed"); Text("Outline").tag("outline_all"); Text("Refuse substitutions").tag("refuse")
                    }
                }
                if !runner.choices.isRaster || runner.choices.frameID == nil {
                    Toggle("Include bleed", isOn: $runner.choices.includeBleed)
                    .help("Export each page’s media box: its trim box grown by its bleed on every side")
                }
                if format == .svg {
                    Picker("Unit", selection: $runner.choices.svgUnit) {
                        ForEach(PageSvgUnit.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    .help("The unit of the SVG’s width and height; its viewBox is in points either way")
                }
            }
            .formStyle(.columns)
            VStack(alignment: .leading, spacing: 4) {
                if runner.choices.isGeographic {
                    Text(runner.choices.frameID == nil
                         ? "A georeferenced page needs exactly one map frame. To export a page with several frames, choose plain PNG, PDF or SVG."
                         : "Only the selected frame is exported in its own axes. The image excludes its page placement, other artwork and bleed.")
                } else if format != .pdf {
                    Text(PageExportRunner.onePagePerFile)
                }
                Text("Export runs from a prepared snapshot of the pages and publishes the file only when it is complete. A cancelled or failed run never replaces an existing file.")
            }
            .font(.caption).foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
            if let problem = runner.problem {
                Text(problem).foregroundStyle(.red).font(.callout)
            }
        }
    }

    private var resolution: some View {
        LabeledContent(runner.choices.format == .pdf ? "Effect resolution" : "Resolution") {
            HStack(spacing: 6) {
                Picker("Resolution", selection: $runner.choices.dpi) {
                    ForEach(presets, id: \.self) { Text("\(Int($0)) dpi").tag($0) }
                }
                .labelsHidden()
                .frame(width: 100)
                .accessibilityLabel("Resolution preset, dots per inch")
                TextField("dpi", value: $runner.choices.dpi, format: .number.precision(.fractionLength(0...2)))
                    .frame(width: 60)
                    .labelsHidden()
                    .help("Dots per inch, at most \(Int(PageExportRunner.maximumDPI))")
                    .accessibilityLabel("Resolution, dots per inch")
                Text("dpi").foregroundStyle(.secondary)
            }
        }
        .accessibilityElement(children: .contain)
    }

    /// The presets, and the typed value when it is none of them.
    private var presets: [Double] {
        let dpi = runner.choices.dpi
        let presets = PageExportRunner.dpiPresets
        return presets.contains(dpi) || !dpi.isFinite ? presets : (presets + [dpi]).sorted()
    }
}
