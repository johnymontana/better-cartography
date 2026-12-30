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
            HStack(alignment: .firstTextBaseline) {
                Label("Export Map", systemImage: "map").font(.headline)
                Spacer()
                Text("\(runner.mapCRS) · Rev. \(runner.mapRevision)").foregroundStyle(.secondary)
            }
            switch runner.phase {
            case let .editing(message):
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        Text(runner.scopeSummary)
                            .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        ExportOptionsForm(runner: runner)
                        Divider()
                        Label(runner.fidelity, systemImage: runner.options.format.isRaster ? "square.grid.3x3" : "point.topleft.down.to.point.bottomright.curvepath")
                            .font(.callout).fixedSize(horizontal: false, vertical: true)
                    }.padding(.trailing, 8)
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(height: runner.formHeight)
                if let message {
                    TerrainDiagnosticsView(messages: [message], maximumHeight: 140)
                }
                editingButtons
            case let .running(status, fraction, cancellable):
                running(status: status, fraction: fraction, cancellable: cancellable)
            case let .finished(files, warnings):
                ExportResultView(files: files, warnings: warnings,
                                 exportAgain: { runner.exportAgain() }, done: { runner.done() })
            case let .recovery(message, files, directory):
                TerrainDiagnosticsView(messages: [message] + files.map(\.path), maximumHeight: 240)
                HStack {
                    if let directory {
                        Button("Reveal Recovery Folder") { NSWorkspace.shared.activateFileViewerSelecting([directory]) }
                    }
                    Spacer()
                    Button("Done") { runner.done() }.keyboardShortcut(.defaultAction)
                }
            }
        }
        .padding(20)
        .frame(width: 480)
        .onDisappear { runner.dismissed() }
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
                    .help(cancellable ? "Request cancellation before publication; a completed export remains saved" : "This export can’t be cancelled")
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
            if runner.hasTerrain {
                Picker("Content", selection: $runner.terrainLayerID) {
                    Text("Entire map").tag("")
                    ForEach(runner.terrainLayers, id: \.id) { layer in
                        Text("Relief only: \(layer.name)").tag(layer.id)
                    }
                }
                if !runner.terrainLayerID.isEmpty {
                    Text("Color relief only, without map backdrop or layer/group opacity. This is not an elevation raster.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Text("Relief uses Final quality and the accepted terrain settings, independently of the canvas preview.")
                    .font(.caption).foregroundStyle(.secondary)
            }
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
            .accessibilityElement(children: .contain)
            LabeledContent("South, North") {
                HStack(spacing: 6) {
                    extentField("Min Y", value: $runner.customExtent.minY)
                    extentField("Max Y", value: $runner.customExtent.maxY)
                }
                .labelsHidden()
            }
            .accessibilityElement(children: .contain)
        }
        if runner.extentMode == .all {
            Text("All layers uses padded source bounds. Artwork beyond the output bounds is clipped. Choose Custom to expand the area.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
        if let bounds = runner.outputBounds {
            LabeledContent("Output bounds") {
                VStack(alignment: .leading, spacing: 3) {
                    Text("X  " + range(bounds.minX, bounds.maxX))
                    Text("Y  " + range(bounds.minY, bounds.maxY))
                }.monospacedDigit().textSelection(.enabled)
            }
        }
        LabeledContent("Map scale") {
            Text(pixelSizeText).monospacedDigit().foregroundStyle(.secondary)
                .help("Map units per \(runner.scaleUnit) once the extent is fitted to the page")
        }
    }

    private func extentField(_ title: String, value: Binding<Double>) -> some View {
        TextField(title, value: value, format: .number.precision(.fractionLength(0...6)).grouping(.never))
            .frame(width: 130)
            .help("\(title), in map units")
            .accessibilityLabel("\(title), map units")
            .accessibilityIdentifier("export-extent-\(title)")
    }

    private func range(_ low: Double, _ high: Double) -> String {
        [low, high].map { $0.formatted(.number.precision(.significantDigits(1...10)).grouping(.never)) }
            .joined(separator: " … ")
    }

    private var pixelSizeText: String {
        if let layout = runner.layout {
            let format = FloatingPointFormatStyle<Double>.number.precision(.significantDigits(1...6))
            if options.format.isRaster {
                return "1 px = \(layout.pixelWidthMapUnits.formatted(format)) × \(layout.pixelHeightMapUnits.formatted(format)) map units"
            }
        }
        guard let units = runner.unitsPerPageUnit else { return "—" }
        let unit = runner.scaleUnit
        return "1 \(unit) = \(units.formatted(.number.precision(.significantDigits(1...6)))) map units"
    }

    // MARK: - Raster

    @ViewBuilder private var rasterControls: some View {
        sizeControls
        rasterFormatControls
    }

    @ViewBuilder private var sizeControls: some View {
        Picker("Size", selection: $runner.options.sizeMode) {
            ForEach(ExportSizeMode.allCases, id: \.self) { Text($0.title).tag($0) }
        }
        .pickerStyle(.segmented)
        if options.sizeMode == .pixels {
            LabeledContent("Pixels") {
                HStack(spacing: 6) {
                    TextField("Width", value: $runner.options.pixelWidth, format: .number)
                        .frame(width: 80)
                        .accessibilityLabel("Pixel width")
                        .accessibilityIdentifier("export-pixel-width")
                    Text("×")
                    TextField("Height", value: $runner.options.pixelHeight, format: .number)
                        .frame(width: 80)
                        .accessibilityLabel("Pixel height")
                        .accessibilityIdentifier("export-pixel-height")
                }
                .labelsHidden()
            }
            .accessibilityElement(children: .contain)
        } else {
            pageControls
        }
        LabeledContent("Resolution") {
            HStack(spacing: 6) {
                Picker("Resolution", selection: $runner.options.dpi) {
                    ForEach(ExportOptions.dpiChoices(including: options.dpi), id: \.self) {
                        Text(ExportOptions.dpiLabel($0)).tag($0)
                    }
                }
                .labelsHidden()
                .frame(width: 100)
                .accessibilityLabel("Resolution preset, dots per inch")
                .accessibilityIdentifier("export-resolution-preset")
                TextField("dpi", value: $runner.options.dpi, format: .number.precision(.fractionLength(0...2)))
                    .frame(width: 60)
                    .labelsHidden()
                    .help("A custom resolution in dots per inch; it sets the size of text and strokes in pixels")
                    .accessibilityLabel("Resolution, dots per inch")
                    .accessibilityIdentifier("export-resolution-dpi")
                Text("dpi").foregroundStyle(.secondary)
            }
        }
        .accessibilityElement(children: .contain)
        LabeledContent("Image") {
            let size = options.pixelSize
            Text("\(size.width) × \(size.height) px").monospacedDigit().foregroundStyle(.secondary)
        }
    }

    @ViewBuilder private var rasterFormatControls: some View {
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
                  ? "The 16-bit container does not add precision to terrain colors, which enter the map at 8 bits per channel"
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

    @ViewBuilder private var pageControls: some View {
        LabeledContent("Paper") {
            HStack(spacing: 6) {
                Picker("Paper", selection: paperBinding) {
                    ForEach(PaperPreset.allCases, id: \.self) { Text($0.title).tag($0) }
                }
                .labelsHidden()
                .frame(width: 110)
                .accessibilityLabel("Paper preset")
                if options.paper != .custom {
                    Picker("Orientation", selection: $runner.options.orientation) {
                        ForEach(PageOrientation.allCases, id: \.self) { Text($0.title).tag($0) }
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                    .accessibilityLabel("Page orientation")
                }
            }
        }
        .accessibilityElement(children: .contain)
        LabeledContent("Page") {
            HStack(spacing: 6) {
                TextField("Width", value: pageLength(width: true), format: .number.precision(.fractionLength(0...2)))
                    .frame(width: 70)
                    .accessibilityLabel("Page width, \(options.pageUnit == .mm ? "millimetres" : "inches")")
                    .accessibilityIdentifier("export-page-width")
                Text("×")
                TextField("Height", value: pageLength(width: false), format: .number.precision(.fractionLength(0...2)))
                    .frame(width: 70)
                    .accessibilityLabel("Page height, \(options.pageUnit == .mm ? "millimetres" : "inches")")
                    .accessibilityIdentifier("export-page-height")
                Picker("Unit", selection: $runner.options.pageUnit) {
                    ForEach(PageUnit.allCases, id: \.self) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
                .frame(width: 80)
                .accessibilityLabel("Page unit")
            }
            .labelsHidden()
        }
        // LabeledContent otherwise merges several interactive controls into
        // one AX row in a columns Form, hiding their editable values.
        .accessibilityElement(children: .contain)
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
        if runner.hasTerrain {
            sizeControls
            Text("Resolution controls embedded relief images. Page size and terrain ground-unit settings remain fixed when Page mode is used.")
                .font(.caption).foregroundStyle(.secondary)
        } else {
            Toggle("Physical page and raster resolution", isOn: $runner.options.svgPhysicalPage)
            if options.svgPhysicalPage { sizeControls }
            else {
                LabeledContent("Size") {
                    Text(runner.canvasSVGSize).monospacedDigit().foregroundStyle(.secondary)
                }
            }
        }
        Picker("Unit", selection: $runner.options.svgUnit) {
            ForEach(ExportSvgUnit.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }
        .pickerStyle(.segmented)
        .help(runner.usesBoundedExport
              ? "Physical width and height expressed in mm, points, or CSS pixels (96 per inch); independent of embedded-image resolution"
              : "The unit of the SVG’s width and height: px shows it at the canvas size in a browser, pt and mm at print size")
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

/// What the export wrote, its warnings, and Reveal, Share and Done; shared
/// by the map and the page export sheets.
struct ExportResultView: View {
    let files: [URL]
    let warnings: [String]
    let exportAgain: () -> Void
    let done: () -> Void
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
                Button("Export Again") { exportAgain() }
                Spacer()
                Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting(files) }
                ShareLink(items: files) { Text("Share…") }
                Button("Done") { done() }
                    .keyboardShortcut(.defaultAction)
            }
        }
    }
}
