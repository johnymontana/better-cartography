// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
import UniformTypeIdentifiers

struct RasterPreparationSheet: View {
    enum Page: String, CaseIterable { case grid = "Grid", bands = "Band values", saved = "Saved", review = "Review" }

    let layerID: String
    let reopened: RasterGridStatus?
    @State private var model: RasterPreparationModel
    @State private var section = Page.grid
    @State private var locked = false
    @State private var pending: RasterGridStatus?
    @Environment(\.dismiss) private var dismiss
    @FocusState private var focus: Bool
    @FocusState private var reviewFocus: Bool
    @AccessibilityFocusState private var readingReview: Bool
    @State private var focusRequested = false

    init(document: MapDocument, layerID: String, saved: RasterGridStatus? = nil) {
        self.layerID = layerID
        reopened = saved
        _model = State(initialValue: RasterPreparationModel(document: document))
    }

    init(model: RasterPreparationModel, layerID: String) {
        self.layerID = layerID
        reopened = nil
        _model = State(initialValue: model)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                StudioHeading("Prepare Raster", isTarget: true).focusable().focused($focus)
                Spacer()
                Picker("Preparation", selection: $section) {
                    ForEach(Page.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }.pickerStyle(.segmented).labelsHidden().frame(width: 342)
            }.padding(14)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if let notice = model.notice { Label(notice, systemImage: "info.circle").textSelection(.enabled) }
                    switch section {
                    case .saved: saved
                    case .review:
                        StudioHeading("Grid review", isTarget: true)
                            .focusable().focused($reviewFocus).accessibilityFocused($readingReview)
                            .onAppear {
                                guard focusRequested else { return }
                                focusRequested = false
                                reviewFocus = true
                                readingReview = true
                            }
                        summary
                    case .grid, .bands:
                        if let info = model.info {
                            StudioHeading(model.layerName)
                            StudioGridFacts(source: info)
                            if section == .bands { source(info) }
                            RasterGridEditor(model: model, grid: section == .grid)
                                .disabled(model.request.isLoading || model.delivery.isLoading)
                        } else if !model.request.isLoading {
                            Text("Choose a readable local GeoTIFF. Network layers must be copied separately.")
                        }
                    }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(16)
            }.id(section)
            Divider()
            footer.padding(14)
        }
        .frame(width: 696, height: 400)
        .onAppear {
            focus = true
            if model.info == nil {
                if let reopened { model.reuse(reopened) } else { model.inspect(layerID) }
            }
            model.refresh()
        }
        .onReceive(model.document.publisher(for: \.isLocked, options: [.initial, .new])) { value in
            locked = value
            if value && model.plan != nil { model.discard("Unlock the map to prepare the grid again.") }
        }
        .onChange(of: model.plan != nil) { _, ready in if ready { section = .review } }
        .onChange(of: model.preview != nil) { _, ready in if ready { section = .review } }
        .onChange(of: model.request.isLoading) { _, running in
            guard !running, let window = model.document.windowForSheet else { return }
            let state = model.preview != nil ? "Raster preview ready for review" :
                model.plan != nil ? "Grid estimate ready for review" : "Raster source checked"
            NSAccessibility.post(element: window.attachedSheet ?? window, notification: .announcementRequested,
                userInfo: [.announcement: model.notice ?? state, .priority: NSAccessibilityPriorityLevel.medium.rawValue])
        }
        .onChange(of: model.document.state.refreshGeneration) { model.documentRefreshed() }
        .onDisappear { model.retire() }
        .interactiveDismissDisabled(model.delivery.isLoading || model.request.isLoading)
        .alert("Use saved settings?", isPresented: Binding(get: { pending != nil }, set: { if !$0 { pending = nil } }),
               presenting: pending) { item in
            Button("Use Settings") { model.reuse(item); section = .grid }
            Button("Cancel", role: .cancel) {}
        } message: { _ in Text("This replaces the settings in the editor and discards any private preview. Existing map layers stay unchanged.") }
    }

    @ViewBuilder private var summary: some View {
        if let report = model.preview { review(report) }
        if let request = model.input {
            StudioHeading("\(request.name) · new local GeoTIFF")
            StudioSourceRow("Source", model.layerName)
            StudioSourceRow("Target", "\(StudioGridText.dimensions(request.size)) · EPSG:\(String(request.targetEpsg))")
            StudioSourceRow("Pixel width × height", request.resolution.map { String($0) }.joined(separator: " × "))
            StudioSourceRow("Mask", request.polygon.map { "Polygon · \($0.count) vertices" } ?? "Grid rectangle")
            StudioSourceRow("Bands", request.bands.map(String.init).joined(separator: ", "))
            StudioSourceRow("Values", "\(request.resampling ?? "Unknown") · \(request.datatype) · \(request.scaling)")
            StudioSourceRow("NoData", "\(request.nodata) · \(request.writeMask ? "Internal mask" : "No internal mask")")
        }
        if let plan = model.plan {
            let e = plan.extent
            StudioSourceRow("Outer edges", "(\(e.minX), \(e.maxY)) → (\(e.maxX), \(e.minY))")
            Text("Up to \(bytes(plan.outputBytes)) output · \(bytes(plan.temporaryBytes)) temporary · \(bytes(plan.workingBytes)) tile budget")
                .font(.callout)
        } else {
            Text("Check Grid and Band values, then Estimate. The preview stays separate until you add the layer.")
        }
    }

    private func bytes(_ size: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: size), countStyle: .file)
    }

    private func source(_ info: RasterGridInput) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(info.bands, id: \.band) { band in
                let role = band.alpha ? " · Alpha" : (band.masked ? " · Masked" : "")
                Text("Band \(band.band) · \(band.datatype) \(band.unit)\(role) · No data \(band.nodata ?? "unset") · Scale \(String(band.scale)) · Offset \(String(band.offset))")
            }
            Text("All selected bands must be valid. Zero alpha and source masks exclude pixels independently of the display style.")
                .foregroundStyle(.secondary)
        }.font(.callout)
    }

    private var saved: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text("Saved preparations").font(.headline)
                    Spacer()
                    if model.listing.isLoading { ProgressView().controlSize(.small) }
                    Button("Refresh") { model.refresh() }
                        .disabled(model.listing.isLoading)
                }
                if model.saved.isEmpty && !model.listing.isLoading {
                    Text("No prepared layers yet.").foregroundStyle(.secondary)
                }
                ForEach(model.saved, id: \.layer) { item in
                    HStack {
                        let name = model.document.state.layers.first { $0.id == item.layer }?.name
                        Text(name ?? item.recipe.request.name)
                        Text(item.stale ? "Source changed or unavailable" : "Current").foregroundStyle(.secondary)
                        Spacer()
                        Button("Reuse Settings…") { pending = item }
                        Button("Export GeoTIFF…") { chooseFile(item) }
                    }
                    ForEach(item.warnings, id: \.self) { Text($0).font(.callout) }
                }
            }
            .padding(6)
        }.disabled(model.request.isLoading || model.delivery.isLoading)
    }

    private func chooseFile(_ item: RasterGridStatus) {
        let panel = NSSavePanel()
        panel.title = "Export Prepared Raster"
        panel.message = "Choose a new filename. Existing files cannot be replaced."
        panel.allowedContentTypes = [.tiff]
        panel.nameFieldStringValue = "Prepared raster.tif"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        model.export(item.layer, to: url)
    }

    private func review(_ report: RasterGridReport) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            StudioHeading("Review · \(report.recipe.validPixels) valid pixels · \(bytes(report.outputBytes))")
            let size = report.recipe.request.size
            if size.count == 2 {
                let count = UInt64(size[0]) * UInt64(size[1])
                if count >= report.recipe.validPixels {
                    StudioSourceRow("Outside or invalid", String(count - report.recipe.validPixels) + " of " + String(count))
                }
            }
            StudioSourceRow("Document revision", String(report.revision))
            StudioSourceRow("Rounded samples", String(report.recipe.roundedSamples))
            StudioSourceRow("Maximum error", String(report.maxError))
            DisclosureGroup("Source and result revisions") {
                StudioSourceRow("Source SHA-256", report.recipe.sourceSha256)
                StudioSourceRow("Result SHA-256", report.recipe.outputSha256)
            }
            ForEach(report.ranges.indices, id: \.self) { index in
                Text("Output band \(index + 1) · \(report.ranges[index].map { String($0) }.joined(separator: " to "))")
            }
            ForEach(report.warnings, id: \.self) { Text($0) }
        }.font(.callout).textSelection(.enabled)
    }

    private var footer: some View {
        HStack(spacing: 9) {
            if model.delivery.isLoading {
                ProgressView("Writing GeoTIFF…").controlSize(.small)
            } else if model.request.isLoading {
                if model.plan == nil {
                    ProgressView("Checking grid…").controlSize(.small)
                } else {
                    TimelineView(.periodic(from: .now, by: 0.25)) { _ in
                        ProgressView("Preparing tiles · \(model.progress)%", value: Double(model.progress), total: 100)
                            .frame(width: 210)
                    }
                }
                Button("Stop") { model.discard("Stop requested. No layer was added.") }
                    .keyboardShortcut(".", modifiers: .command)
            } else if model.needsInspection {
                Text("Check the source before estimating.").font(.callout)
                Button("Recheck Source") {
                    if model.draft.source.isEmpty { model.inspect(layerID) } else { model.recheck() }
                }
            } else if model.plan == nil {
                if locked { Text("Unlock this map to estimate.").font(.callout) }
                else if let blocker = model.blocker { Text(blocker).font(.callout).lineLimit(2).help(blocker) }
                else { Text("Adds a new layer. The source stays intact.").font(.callout) }
            } else {
                Text(model.preview == nil ? "Storage estimate" : "Preview · awaiting Add").font(.callout.weight(.medium))
            }
            Spacer()
            Button("Close") { dismiss() }.keyboardShortcut(.cancelAction)
                .disabled(model.delivery.isLoading || model.request.isLoading)
            if !model.delivery.isLoading && !model.request.isLoading {
                if model.plan == nil {
                    Button("Estimate") { model.estimate() }.disabled(locked || !model.canEstimate)
                        .buttonStyle(.borderedProminent)
                } else {
                    Button("Discard") { model.discard(); section = .grid }
                    if section != .review {
                        Button("Review Grid") { focusRequested = true; section = .review }
                    } else if model.preview == nil {
                        Button("Prepare Preview") { model.run() }.disabled(locked).buttonStyle(.borderedProminent)
                    } else {
                        Button("Add Layer") { if model.apply() { dismiss() } }.disabled(locked || !model.canApply)
                            .buttonStyle(.borderedProminent)
                    }
                }
            }
        }
    }
}

private struct RasterGridEditor: View {
    @Bindable var model: RasterPreparationModel
    let grid: Bool

    var body: some View {
        if grid {
            GroupBox("Target grid") {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        field("Result name", $model.draft.name)
                        field("Bands in order, separated by commas", $model.draft.bands)
                            .disabled(model.draft.classDatasetID != nil)
                    }
                    HStack {
                        field("Target EPSG", $model.draft.epsg)
                        field("Left edge (x)", $model.draft.west)
                        field("Top edge (y)", $model.draft.north)
                    }
                    HStack {
                        field("Pixel width", $model.draft.xStep)
                        field("Pixel height", $model.draft.yStep)
                        field("Columns", $model.draft.columns)
                        field("Rows", $model.draft.rows)
                    }
                    Text("Use positive pixel sizes in the target CRS. Changing EPSG requires entering the new grid coordinates.")
                        .foregroundStyle(.secondary)
                    Text("Polygon mask (optional) · One x, y vertex per line in target coordinates. Omit the closing point.")
                    TextEditor(text: $model.draft.polygon).frame(minHeight: 52)
                        .accessibilityLabel("Mask vertices")
                }.padding(6)
            }
        } else {
            GroupBox("Stored values") {
                VStack(alignment: .leading, spacing: 8) {
                    if let edition = model.draft.classDatasetID {
                        Label("Keep the class legend for \(edition)", systemImage: "swatchpalette")
                    }
                    Toggle("Category codes · nearest sampling, raw values", isOn: $model.draft.categorical)
                        .disabled(model.draft.classDatasetID != nil)
                    if !model.draft.categorical {
                        HStack {
                            Picker("Sampling", selection: $model.draft.resampling) {
                                Text("Choose…").tag("")
                                Text("Nearest").tag("nearest")
                                Text("Bilinear").tag("bilinear")
                            }
                            Picker("Scale and offset", selection: $model.draft.scaling) {
                                Text("Preserve tags").tag("preserve")
                                Text("Apply to values").tag("apply")
                            }
                        }
                    }
                    HStack {
                        Picker("Output type", selection: $model.draft.datatype) {
                            ForEach(["uint8", "int16", "float32", "float64"], id: \.self) { Text($0).tag($0) }
                        }
                        field("Output nodata", $model.draft.nodata)
                        Toggle("Internal mask", isOn: $model.draft.writeMask)
                    }
                }.padding(6)
            }
        }
    }

    private func field(_ title: String, _ binding: Binding<String>) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title).font(.callout)
            TextField(title, text: binding).labelsHidden().accessibilityLabel(Text(title))
        }
    }
}
