// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// File › Export…: the format and its options, then the run's progress and
/// its result. The current view, every layer or a custom extent is
/// exported; `ExportRunner` does the work.
struct ExportSheet: View {
    @Bindable var runner: ExportRunner

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Export Map").font(.headline)
            switch runner.phase {
            case let .editing(message):
                ExportOptionsForm(runner: runner)
                if let message {
                    Label(message, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                }
                editingButtons
            case let .running(status, fraction, cancellable):
                running(status: status, fraction: fraction, cancellable: cancellable)
            case let .finished(files, warnings):
                ExportResultView(runner: runner, files: files, warnings: warnings)
            }
        }
        .padding(20)
        .frame(width: 460)
    }

    private var editingButtons: some View {
        HStack {
            Button("Defaults") { runner.resetToDefaults() }
                .help("Restore the default choices for \(runner.options.format.title)")
            Spacer()
            Button("Cancel", role: .cancel) { runner.done() }
                .keyboardShortcut(.cancelAction)
            Button("Export…") { runner.chooseDestinationAndExport() }
                .keyboardShortcut(.defaultAction)
                .disabled(runner.problem != nil)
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
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { runner.cancel() }
                    .keyboardShortcut(.cancelAction)
                    .disabled(!cancellable)
                    .help(cancellable ? "Stop the export; nothing is written" : "This export can’t be cancelled")
            }
        }
    }
}

/// The options of the current format; controls that do not apply to it are
/// left out or disabled.
private struct ExportOptionsForm: View {
    @Bindable var runner: ExportRunner

    private var options: ExportOptions { runner.options }

    var body: some View {
        Form {
            Picker("Format", selection: Binding(get: { options.format }, set: { runner.select(format: $0) })) {
                ForEach(ExportFormat.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            extentControls
            if options.format.isRaster {
                rasterControls
            } else {
                svgControls
            }
            if let problem = runner.problem {
                Text(problem).foregroundStyle(.red).font(.callout)
            }
        }
        .formStyle(.columns)
    }

    // MARK: - Extent

    @ViewBuilder private var extentControls: some View {
        Picker("Extent", selection: $runner.extentMode) {
            ForEach(ExportExtentMode.allCases, id: \.self) { Text($0.title).tag($0) }
        }
        .pickerStyle(.segmented)
        .help("The part of the map to export; it is widened to the page’s shape, never cropped, and the canvas does not move")
        if runner.extentMode == .custom {
            LabeledContent("West, East") {
                HStack(spacing: 6) {
                    extentField("Min X", value: $runner.customExtent.minX)
                    extentField("Max X", value: $runner.customExtent.maxX)
                }
                .labelsHidden()
            }
            LabeledContent("South, North") {
                HStack(spacing: 6) {
                    extentField("Min Y", value: $runner.customExtent.minY)
                    extentField("Max Y", value: $runner.customExtent.maxY)
                }
                .labelsHidden()
            }
        }
        LabeledContent(options.format.isRaster ? "Pixel size" : "Point size") {
            Text(pixelSizeText).monospacedDigit().foregroundStyle(.secondary)
                .help("Map units per \(options.format.isRaster ? "pixel" : "point") once the extent is fitted to the page")
        }
    }

    private func extentField(_ title: String, value: Binding<Double>) -> some View {
        TextField(title, value: value, format: .number.precision(.fractionLength(0...6)).grouping(.never))
            .frame(width: 130)
            .help("\(title), in map units")
    }

    private var pixelSizeText: String {
        guard let units = runner.unitsPerPageUnit else { return "—" }
        let unit = options.format.isRaster ? "px" : "pt"
        return "1 \(unit) = \(units.formatted(.number.precision(.significantDigits(1...6)))) map units"
    }

    // MARK: - Raster

    @ViewBuilder private var rasterControls: some View {
        Picker("Size", selection: $runner.options.sizeMode) {
            ForEach(ExportSizeMode.allCases, id: \.self) { Text($0.title).tag($0) }
        }
        .pickerStyle(.segmented)
        if options.sizeMode == .pixels {
            LabeledContent("Pixels") {
                HStack(spacing: 6) {
                    TextField("Width", value: $runner.options.pixelWidth, format: .number)
                        .frame(width: 80)
                    Text("×")
                    TextField("Height", value: $runner.options.pixelHeight, format: .number)
                        .frame(width: 80)
                }
                .labelsHidden()
            }
        } else {
            pageControls
        }
        LabeledContent("Resolution") {
            HStack(spacing: 6) {
                Picker("Resolution", selection: $runner.options.dpi) {
                    ForEach(dpiChoices, id: \.self) { Text("\(Int($0)) dpi").tag($0) }
                }
                .labelsHidden()
                .frame(width: 100)
                TextField("dpi", value: $runner.options.dpi, format: .number.precision(.fractionLength(0...2)))
                    .frame(width: 60)
                    .labelsHidden()
                    .help("A custom resolution in dots per inch; it sets the size of text and strokes in pixels")
                Text("dpi").foregroundStyle(.secondary)
            }
        }
        LabeledContent("Image") {
            let size = options.pixelSize
            Text("\(size.width) × \(size.height) px").monospacedDigit().foregroundStyle(.secondary)
        }
        if options.format == .jpeg {
            LabeledContent("Background") {
                Text("White").foregroundStyle(.secondary)
                    .help("A JPEG has no transparency")
            }
            Toggle("Write a world file and .prj", isOn: .constant(true))
                .disabled(true)
                .help("A JPEG holds no georeferencing, so .jgw and .prj are always written next to it")
            jpegQualityControl
        } else {
            Picker("Background", selection: $runner.options.background) {
                ForEach(ExportBackground.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            Toggle("Write a world file and .prj", isOn: $runner.options.worldFile)
                .help(options.format == .tiff
                      ? "A GeoTIFF is georeferenced anyway; the .tfw is for software that ignores its tags"
                      : "Write .\(options.format.worldFileExtension) and .prj next to the image")
            Picker("Compression", selection: $runner.options.compression) {
                ForEach(ExportCompression.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            .disabled(options.format != .tiff)
            .help(options.format == .tiff ? "GeoTIFF compression" : "PNG is always compressed")
            Picker("Bits", selection: $runner.options.bits) {
                ForEach(ExportOptions.tiffBits, id: \.self) { Text("\($0)-bit").tag($0) }
            }
            .pickerStyle(.segmented)
            .disabled(options.format != .tiff)
            .help(options.format == .tiff
                  ? "Bits per sample: 16 draws the map with 16-bit precision, for further processing"
                  : "16 bits a sample are for GeoTIFF only")
        }
    }

    /// The JPEG quality, 1 to 100, as a slider and its value.
    private var jpegQualityControl: some View {
        LabeledContent("Quality") {
            HStack(spacing: 6) {
                Slider(
                    value: Binding(
                        get: { Double(options.jpegQuality) },
                        set: { runner.options.jpegQuality = Int($0.rounded()) }),
                    in: Double(ExportOptions.qualityRange.lowerBound)...Double(ExportOptions.qualityRange.upperBound),
                    step: 1
                ) { Text("Quality") }
                    .labelsHidden()
                    .frame(width: 180)
                Text("\(options.jpegQuality)").monospacedDigit().frame(width: 30, alignment: .trailing)
            }
            .help("JPEG quality: higher is sharper and larger; below 90 colour is stored at half resolution")
        }
    }

    /// The presets, plus a custom resolution typed in the field.
    private var dpiChoices: [Double] {
        let presets = ExportOptions.dpiPresets
        return presets.contains(options.dpi) || !(options.dpi > 0) ? presets : (presets + [options.dpi]).sorted()
    }

    @ViewBuilder private var pageControls: some View {
        LabeledContent("Paper") {
            HStack(spacing: 6) {
                Picker("Paper", selection: paperBinding) {
                    ForEach(PaperPreset.allCases, id: \.self) { Text($0.title).tag($0) }
                }
                .labelsHidden()
                .frame(width: 110)
                if options.paper != .custom {
                    Picker("Orientation", selection: $runner.options.orientation) {
                        ForEach(PageOrientation.allCases, id: \.self) { Text($0.title).tag($0) }
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                }
            }
        }
        LabeledContent("Page") {
            HStack(spacing: 6) {
                TextField("Width", value: pageLength(width: true), format: .number.precision(.fractionLength(0...2)))
                    .frame(width: 70)
                Text("×")
                TextField("Height", value: pageLength(width: false), format: .number.precision(.fractionLength(0...2)))
                    .frame(width: 70)
                Picker("Unit", selection: $runner.options.pageUnit) {
                    ForEach(PageUnit.allCases, id: \.self) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
                .frame(width: 80)
            }
            .labelsHidden()
        }
    }

    /// Choosing Custom starts from the page shown.
    private var paperBinding: Binding<PaperPreset> {
        Binding(
            get: { options.paper },
            set: { paper in
                if paper == .custom {
                    let page = options.pageMillimetres
                    runner.options.customWidthMm = page.width
                    runner.options.customHeightMm = page.height
                }
                runner.options.paper = paper
            })
    }

    /// A page side in the chosen unit; typing one makes the page custom.
    private func pageLength(width: Bool) -> Binding<Double> {
        Binding(
            get: {
                let page = options.pageMillimetres
                return options.display(width ? page.width : page.height)
            },
            set: { value in
                var next = runner.options
                let page = next.pageMillimetres
                next.customWidthMm = width ? next.millimetres(value) : page.width
                next.customHeightMm = width ? page.height : next.millimetres(value)
                next.paper = .custom
                runner.options = next
            })
    }

    // MARK: - SVG

    @ViewBuilder private var svgControls: some View {
        LabeledContent("Size") {
            Text("The canvas, in points").foregroundStyle(.secondary)
        }
        Picker("Unit", selection: $runner.options.svgUnit) {
            ForEach(ExportSvgUnit.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }
        .pickerStyle(.segmented)
        .help("The unit of the SVG’s width and height: px shows it at the canvas size in a browser, pt and mm at print size")
        LabeledContent("Precision") {
            // The stepper's own label is hidden: in a columns form it would
            // take the label column and push "Precision" out of line.
            HStack(spacing: 6) {
                Text("\(options.svgPrecision) decimal places").monospacedDigit()
                Stepper("Precision", value: $runner.options.svgPrecision, in: ExportOptions.precisionRange)
                    .labelsHidden()
            }
        }
        Toggle("Illustrator profile", isOn: $runner.options.illustrator)
            .help("Name groups and paths after layers and features, as Illustrator’s Layers panel shows them")
        Toggle("Link images", isOn: $runner.options.linkImages)
            .help("Write images as PNG files next to the SVG instead of embedding them")
        Toggle("Outline text", isOn: $runner.options.outlineText)
            .help("Write text as glyph outlines, so it looks the same where the fonts are not installed")
    }
}

/// What the export wrote, its warnings, and Reveal, Share and Done.
private struct ExportResultView: View {
    let runner: ExportRunner
    let files: [URL]
    let warnings: [String]
    @State private var showWarnings = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("Exported", systemImage: "checkmark.circle").foregroundStyle(.green)
            VStack(alignment: .leading, spacing: 2) {
                ForEach(files, id: \.self) { file in
                    Text(file.lastPathComponent)
                        .font(.callout.monospaced())
                        .textSelection(.enabled)
                        .help(file.path)
                }
            }
            if !warnings.isEmpty {
                DisclosureGroup(isExpanded: $showWarnings) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 4) {
                            ForEach(Array(warnings.enumerated()), id: \.offset) { _, warning in
                                Text(warning).font(.callout).textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                    }
                    .frame(maxHeight: 140)
                } label: {
                    Label(warnings.count == 1 ? "1 warning" : "\(warnings.count) warnings",
                          systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.orange)
                }
            }
            HStack {
                Button("Export Again") { runner.exportAgain() }
                Spacer()
                Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting(files) }
                ShareLink(items: files) { Text("Share…") }
                Button("Done") { runner.done() }
                    .keyboardShortcut(.defaultAction)
            }
        }
    }
}
