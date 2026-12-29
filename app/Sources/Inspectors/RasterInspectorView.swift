// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

#if DEBUG
/// Hostless regressions may pause after real metadata preparation, before
/// native admission. No prepared value or document authority is replaced.
@MainActor enum RasterStyleLifecycleTestHooks {
    static var afterPrepare: (@MainActor () async -> Void)?
}
#endif

struct RasterStylePendingError: LocalizedError {
    var reason: String? = nil
    var errorDescription: String? {
        reason ?? "The raster style is still being checked. Wait for the check to finish, then try saving or closing again. Your edit is retained."
    }
}

/// The style of the selected raster layer, shown under the layer list in
/// place of `StyleInspectorView`: single band through a ramp, or RGB with
/// levels; resampling and nodata. A locked layer's style is shown disabled.
struct RasterInspectorView: View {
    let state: DocumentState
    let document: MapDocument
    var selectedLayerID: String?
    @Environment(\.inspectorPresentationContext) private var presentation

    var body: some View {
        let target = presentation?.pendingRasterID ?? selectedLayerID ?? state.selectedLayerID
        let layer = state.layers.first { $0.id == target && $0.kind == "raster" }
        if let id = target, layer != nil || presentation?.pendingRasterID == id {
            VStack(alignment: .leading, spacing: 0) {
                Divider()
                RasterStyleEditor(
                    layerID: id, revision: state.refreshGeneration,
                    // The engine refuses style edits to locked layers.
                    locked: state.isLocked(id) || layer == nil,
                    warnings: layer.map { StyleInspectorView.warnings(state.renderWarnings, about: $0.name) } ?? [],
                    document: document)
                    .id(id)
                    .padding(12)
            }
        }
    }
}

/// Edits one raster layer's style through the engine's typed record
/// (`Engine.rasterStyle`). As in `StyleEditor`, every control edits a local
/// copy that goes to the engine in one `setRasterStyle` call, one undo step,
/// once the edits settle (100 ms: a slider drag is one change); text fields
/// hand their value on on Return or when they lose focus.
private struct RasterStyleEditor: View {
    let layerID: String
    /// `DocumentState.refreshGeneration`; a change means the engine may have changed
    /// the style (undo, redo, another window), so it is read again.
    let revision: Int
    let locked: Bool
    /// The last canvas render's warnings about this layer (a file that
    /// cannot be read).
    let warnings: [String]
    let document: MapDocument

    private static let debounceDelay = Duration.milliseconds(100)

    /// The style being edited: the engine's, plus any edit not yet sent;
    /// `nil` until the first read.
    @State private var style: RasterStyleSpec?
    /// The style as the engine last reported it.
    @Environment(\.inspectorPresentationContext) private var presentation
    @State private var editorID: String?
    @State private var committed: RasterStyleSpec?
    @State private var debounce: Task<Void, Never>?
    /// The accepted value remains document-owned after its raw field clears,
    /// including the off-main metadata read. No native admission spans that read.
    @State private var pendingStyle = PendingTerrainEdit()
    @State private var numericDraftID = UUID()
    @State private var preparation: Task<Void, Never>?
    @State private var preparationID: UUID?
    @State private var saving = false
    @State private var preparing = false
    /// The raster's bands as GDAL reports them, read once per layer off the
    /// main actor; `nil` while it loads or when the file cannot be read.
    @State private var source: RasterLayerInspection?
    @State private var sourceError: String?
    @State private var editError: String?
    @State private var effects: [EffectsTarget.Record.Row] = []
    @State private var effectsError: String?
    @State private var retry = 0
    @State private var documentLocked = false
    private var info: RasterInfoSpec? { source?.info }
    private struct ReadKey: Equatable {
        let id, crs: String
        let generation, retry: Int
        let warnings: [String]
    }
    private var readKey: ReadKey {
        ReadKey(id: layerID, crs: document.state.crs, generation: document.state.sourceGeneration,
                retry: retry, warnings: warnings)
    }
    @State private var ramps: [ColorRamp] = []
    /// Each ramp's menu image, by name.
    @State private var rampImages: [String: NSImage] = [:]
    /// The band settings of the mode switched away from, to switch back to.
    @State private var otherMode: BandStyleSpec?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Raster").font(.headline)
                Spacer()
                Button("Prepare…") {
                    flush()
                    preparing = true
                }
                .disabled(saving || editError != nil || sourceError != nil)
                .help("Crop, mask, reproject or export prepared GeoTIFFs")
                .sheet(isPresented: $preparing) {
                    RasterPreparationSheet(document: document, layerID: layerID)
                }
            }
            RasterReadout(state: document.state, layerID: layerID, source: source,
                          failure: sourceError, retry: {
                              guard ownsCurrentDocument else { return }
                              do { try document.recheckRaster(layerID); retry &+= 1 }
                              catch { sourceError = RasterDisplay.diagnostic(tableErrorMessage(error)) }
                          })
            if !warnings.isEmpty {
                Text("Last render · Check the source and bands, then redraw the map.").font(.callout)
                TerrainDiagnosticsView(messages: warnings.map(RasterDisplay.diagnostic))
            }
            if let style {
                Divider()
                if let editError {
                    TerrainDiagnosticsView(messages: [editError])
                    HStack {
                        Button("Retry Edit") { flush() }.disabled(saving || locked || documentLocked)
                        Button("Discard Edit") { discardPendingStyle() }
                    }.controlSize(.small)
                } else if let info, let reason = RasterDisplay.problem(style.bands, count: info.bands) {
                    Text(reason).font(.callout)
                }
                Group {
                    modePicker(style.bands)
                    switch style.bands {
                    case let .singleBand(band, ramp, min, max, interpolate):
                        singleBandControls(band: band, ramp: ramp, min: min, max: max, interpolate: interpolate)
                    case let .rgb(red, green, blue, alpha, levels):
                        rgbControls(red: red, green: green, blue: blue, alpha: alpha, levels: levels)
                    }
                    Divider()
                    Picker("Resampling", selection: resampling) {
                        Text("Nearest").tag(Resampling.nearest)
                        Text("Bilinear").tag(Resampling.bilinear)
                        Text("Cubic").tag(Resampling.cubic)
                    }
                    .help("How source pixels are resampled to the screen: Nearest keeps cells crisp, "
                        + "Bilinear and Cubic smooth them")
                    Toggle("Transparent NoData", isOn: nodataTransparent)
                        .help("Pixels holding a band’s nodata value are transparent; off draws the nodata "
                            + "value as a value. Outside the raster is always transparent")
                }
                .disabled(locked || saving || documentLocked || sourceError != nil)
            }
            if saving {
                HStack {
                    ProgressView().controlSize(.small)
                    Text("Checking raster…").font(.caption).foregroundStyle(.secondary)
                }
            }
            Divider()
            HStack {
                Button("Layer Effects…") {
                    guard document.state.selectedLayerID == layerID, ownsCurrentDocument else { return }
                    (document.windowForSheet?.windowController as? MapWindowController)?.editLayerEffects(nil)
                }
                .disabled(locked || documentLocked || saving || pendingStyle.isPending ||
                          document.state.selectedLayerID != layerID)
                Spacer()
                if effectsError == nil {
                    Text(effects.isEmpty ? "None" : "\(effects.filter(\.enabled).count) of \(effects.count) on")
                        .foregroundStyle(.secondary)
                }
            }
            if let effectsError { TerrainDiagnosticsView(messages: [effectsError]) }
            ForEach(effects) { effect in
                Label(effect.kind.type.replacingOccurrences(of: "_", with: " ").capitalized,
                      systemImage: effect.enabled ? "checkmark.circle" : "circle")
                    .font(.callout).accessibilityValue(effect.enabled ? "Enabled" : "Off")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onChange(of: revision, initial: true) { load() }
        .task(id: readKey) { await loadInfo(readKey) }
        .onReceive(document.publisher(for: \.isLocked, options: [.initial, .new])) { documentLocked = $0 }
        .onDisappear { if presentation?.suppressesImplicitCommit != true { flush() } }
    }

    // MARK: - Mode

    private enum Mode: Hashable { case singleBand, rgb }

    private func modePicker(_ bands: BandStyleSpec) -> some View {
        Picker("Mode", selection: Binding(get: { Self.mode(of: bands) }, set: { switchMode(to: $0) })) {
            Text("Single band").tag(Mode.singleBand)
            Text("RGB").tag(Mode.rgb)
        }
        .pickerStyle(.segmented)
        // RGB's default bands depend on how many the raster has: wait for
        // GDAL's answer rather than guess bands the file may not have.
        .disabled((info?.bands ?? 0) == 0)
        .help("Draw one band through a colour ramp, or three bands as red, green and blue")
    }

    private static func mode(of bands: BandStyleSpec) -> Mode {
        if case .singleBand = bands { return .singleBand }
        return .rgb
    }

    /// Switch mode, back to the settings the other mode had in this editor,
    /// or to the engine's defaults for it: band 1 through viridis; bands 1–3
    /// (as far as the raster has them) with GDAL's alpha band.
    private func switchMode(to mode: Mode) {
        guard let current = style?.bands, Self.mode(of: current) != mode else { return }
        let next: BandStyleSpec
        if let other = otherMode, Self.mode(of: other) == mode {
            next = other
        } else if mode == .singleBand {
            next = .singleBand(band: 1, ramp: .named(name: "viridis"), min: nil, max: nil, interpolate: true)
        } else {
            let count = max(info?.bands ?? 1, 1)
            next = .rgb(
                red: 1, green: min(2, count), blue: min(3, count), alpha: info?.alphaBand,
                levels: LevelsSpec(black: 0, white: 255, gamma: 1))
        }
        otherMode = current
        edit { $0.bands = next }
    }

    // MARK: - Single band

    @ViewBuilder
    private func singleBandControls(
        band: UInt32, ramp: RampSpec, min: Double?, max: Double?, interpolate: Bool
    ) -> some View {
        bandPicker("Band", selection: Binding(get: { band }, set: { new in
            editSingle { b, _, _, _, _ in b = new }
        }), used: [band])
        .help("The band drawn through the ramp")
        rampPicker(ramp: ramp)
        RampStrip(colors: rampColors(ramp), stepped: !interpolate)
            .frame(height: 10)
            .accessibilityHidden(true)
        LabeledContent("Range") {
            HStack(spacing: 4) {
                rangeField("Min", value: min) { new in editSingle { _, _, lo, _, _ in lo = new } }
                Text("–").foregroundStyle(.secondary)
                rangeField("Max", value: max) { new in editSingle { _, _, _, hi, _ in hi = new } }
            }
        }
        .help("The data values the ramp is stretched from and to; empty takes the band’s approximate "
            + "minimum and maximum, computed once from an overview")
        HStack {
            Toggle("Stepped", isOn: Binding(get: { !interpolate }, set: { stepped in
                editSingle { _, _, _, _, i in i = !stepped }
            }))
            .help("Step between colours instead of blending: a named ramp becomes as many equal classes "
                + "as it has colours, stops hold their colour up to the next")
            Spacer()
            Button("From data") {
                editSingle { _, _, lo, hi, _ in lo = nil; hi = nil }
            }
            .disabled(min == nil && max == nil)
            .help("Clear Min and Max: stretch the ramp over the band’s approximate minimum and maximum")
        }
    }

    private func rampPicker(ramp: RampSpec) -> some View {
        let selected: String = if case let .named(name) = ramp { name } else { "" }
        return Picker("Ramp", selection: Binding(get: { selected }, set: { name in
            guard !name.isEmpty else { return }
            editSingle { _, r, _, _, _ in r = .named(name: name) }
        })) {
            if selected.isEmpty {
                Text("Custom stops").tag("")
            }
            ForEach(ramps, id: \.name) { ramp in
                Label {
                    Text(ramp.name)
                } icon: {
                    if let image = rampImages[ramp.name] { Image(nsImage: image) }
                }
                .tag(ramp.name)
            }
        }
        .help("The library ramp the band is drawn through (`carto style ramps`), stretched from Min to Max")
    }

    private func rangeField(_ title: String, value: Double?, set: @escaping (Double?) -> Void) -> some View {
        InspectorOptionalNumberField(title: title, value: Binding(get: { value }, set: set), prompt: "data", onCommit: retainNumericDraft)
            .labelsHidden()
            .multilineTextAlignment(.trailing)
            .frame(minWidth: 48, maxWidth: 90)
            .accessibilityLabel(title)
    }

    /// The colours the strip shows: a library ramp's, or the stops'.
    private func rampColors(_ ramp: RampSpec) -> [Color] {
        switch ramp {
        case let .named(name):
            return ramps.first(where: { $0.name == name })?.stops.map(\.color) ?? []
        case let .stops(stops):
            return stops.map(\.color.color)
        }
    }

    // MARK: - RGB

    @ViewBuilder
    private func rgbControls(red: UInt32, green: UInt32, blue: UInt32, alpha: UInt32?, levels: LevelsSpec) -> some View {
        let used = [red, green, blue] + (alpha.map { [$0] } ?? [])
        bandPicker("Red", selection: Binding(get: { red }, set: { new in
            editRgb { r, _, _, _, _ in r = new }
        }), used: used)
        bandPicker("Green", selection: Binding(get: { green }, set: { new in
            editRgb { _, g, _, _, _ in g = new }
        }), used: used)
        bandPicker("Blue", selection: Binding(get: { blue }, set: { new in
            editRgb { _, _, b, _, _ in b = new }
        }), used: used)
        Picker("Alpha", selection: Binding(get: { alpha }, set: { new in
            editRgb { _, _, _, a, _ in a = new }
        })) {
            Text("None").tag(UInt32?.none)
            ForEach(bandChoices(used), id: \.self) { band in
                bandTitle(band).tag(UInt32?.some(band)).disabled(!RasterOptions.available(band, count: info?.bands))
            }
        }
        .help("The band drawn as opacity, if any")
        levelSlider("Black point", value: levels.black, range: 0...255) { new in
            editRgb { _, _, _, _, l in l.black = RasterOptions.black(new, white: l.white) }
        }
        .help("The value drawn black: each channel is ((v − black) / (white − black)) ^ (1 / gamma), clamped")
        levelSlider("White point", value: levels.white, range: 0...255) { new in
            editRgb { _, _, _, _, l in l.white = RasterOptions.white(new, black: l.black) }
        }
        .help("The value drawn white; above 255 for a 16-bit image")
        gammaSlider(levels.gamma)
    }

    private func levelSlider(
        _ title: String, value: Double, range: ClosedRange<Double>, set: @escaping (Double) -> Void
    ) -> some View {
        LabeledContent(title) {
            HStack(spacing: 6) {
                Slider(value: Binding(get: { min(max(value, range.lowerBound), range.upperBound) }, set: set),
                       in: range)
                    .accessibilityLabel(title)
                InspectorNumberField(title: title, value: Binding(get: { value }, set: set), onCommit: retainNumericDraft)
                    .labelsHidden()
                    .multilineTextAlignment(.trailing)
                    .frame(width: 52)
            }
        }
    }

    private func gammaSlider(_ gamma: Double) -> some View {
        LabeledContent("Gamma") {
            HStack(spacing: 6) {
                Slider(value: Binding(get: { RasterOptions.position(ofGamma: gamma) }, set: { position in
                    editRgb { _, _, _, _, l in l.gamma = RasterOptions.gamma(atPosition: position) }
                }), in: 0...1)
                .accessibilityLabel("Gamma")
                .accessibilityValue(Text(gamma, format: .number.precision(.fractionLength(0...2))))
                InspectorNumberField(title: "Gamma", value: Binding(get: { gamma }, set: { new in
                    editRgb { _, _, _, _, l in l.gamma = RasterOptions.clampedGamma(new) }
                }), onCommit: retainNumericDraft)
                    .labelsHidden()
                    .multilineTextAlignment(.trailing)
                    .frame(width: 52)
            }
        }
        .help("Above 1 brightens the mid-tones, below 1 darkens them (0.2–5; the slider is logarithmic)")
    }

    // MARK: - Shared controls

    private func bandChoices(_ used: [UInt32]) -> [UInt32] {
        RasterOptions.bands(count: info?.bands ?? 0, including: used)
    }

    private func bandPicker(_ title: String, selection: Binding<UInt32>, used: [UInt32]) -> some View {
        Picker(title, selection: selection) {
            ForEach(bandChoices(used), id: \.self) { band in
                bandTitle(band).tag(band).disabled(!RasterOptions.available(band, count: info?.bands))
            }
        }
    }

    private func bandTitle(_ band: UInt32) -> Text {
        if let info, !RasterOptions.available(band, count: info.bands) {
            return Text("Band \(band) · Missing")
        }
        return Text("Band \(band)")
    }

    private var resampling: Binding<Resampling> {
        Binding(get: { style?.resampling ?? .bilinear }, set: { new in edit { $0.resampling = new } })
    }

    private var nodataTransparent: Binding<Bool> {
        Binding(get: { style?.nodataTransparent ?? true }, set: { new in edit { $0.nodataTransparent = new } })
    }

    // MARK: - Editing

    /// Change the edited copy and schedule the commit.
    private func edit(_ change: (inout RasterStyleSpec) -> Void) {
        guard var next = style else { return }
        change(&next)
        style = next
        scheduleCommit()
    }

    private func editSingle(
        _ change: (inout UInt32, inout RampSpec, inout Double?, inout Double?, inout Bool) -> Void
    ) {
        edit { s in
            guard case .singleBand(var band, var ramp, var lo, var hi, var interpolate) = s.bands else { return }
            change(&band, &ramp, &lo, &hi, &interpolate)
            s.bands = .singleBand(band: band, ramp: ramp, min: lo, max: hi, interpolate: interpolate)
        }
    }

    private func editRgb(
        _ change: (inout UInt32, inout UInt32, inout UInt32, inout UInt32?, inout LevelsSpec) -> Void
    ) {
        edit { s in
            guard case .rgb(var r, var g, var b, var a, var levels) = s.bands else { return }
            change(&r, &g, &b, &a, &levels)
            s.bands = .rgb(red: r, green: g, blue: b, alpha: a, levels: levels)
        }
    }

    private func scheduleCommit() {
        guard ownsCurrentDocument else { return }
        debounce?.cancel()
        editError = nil
        guard style != committed else { clearPendingStyle(); return }
        // Raw fields are accepted by inspectorEdits. The existing throwing
        // value/work registry covers this later phase without blocking another
        // raw Return during the debounce or inventing a second style/history.
        presentation?.pendingRasterID = layerID
        pendingStyle.set(in: document.terrainEdits,
                         validate: { throw RasterStylePendingError(reason: editError) },
                         commit: { throw RasterStylePendingError() },
                         discard: { discardPendingStyle() })
        debounce = Task {
            try? await Task.sleep(for: Self.debounceDelay)
            guard !Task.isCancelled else { return }
            flush()
        }
    }

    // A refused edit stays bound to this layer until corrected or discarded.
    private func flush() {
        debounce?.cancel()
        debounce = nil
        guard ownsCurrentDocument else { return }
        guard !saving, let committed, let edit = style, edit != committed else { return }
        guard document.state.layers.contains(where: { $0.id == layerID && $0.kind == "raster" }) else {
            editError = "Raster removed. Restore it with Undo or Redo, or discard this edit."
            return
        }
        guard !document.isLocked, !document.state.isLocked(layerID) else {
            editError = "Unlock the map and layer, then retry or discard this edit."
            return
        }
        if let sourceError { editError = sourceError; return }
        if let info, let problem = RasterDisplay.problem(edit.bands, count: info.bands) {
            editError = problem
            return
        }
        editError = nil
        saving = true
        let requestID = UUID()
        preparationID = requestID
        let engine = document.engine
        let incarnation = engine.documentLifecycleControl().incarnationId()
        let id = layerID
        preparation = Task {
            do {
                // Preparation reads metadata but cannot mutate history.
                let prepared = try await Task.detached(priority: .userInitiated) {
                    try engine.prepareInspectedRasterStyle(layerId: id, style: edit)
                }.value
                #if DEBUG
                if let afterPrepare = RasterStyleLifecycleTestHooks.afterPrepare { await afterPrepare() }
                #endif
                guard ownsCurrentDocument, !Task.isCancelled, preparationID == requestID else { return }
                // Preserve the user's post-snapshot draft, but prepare again
                // against the fork. Never apply the previous instance's result.
                if engine.documentLifecycleControl().incarnationId() != incarnation {
                    saving = false
                    flush()
                    return
                }
                // Apply and register undo in the same main-actor turn, so
                // another edit or Undo cannot interleave those operations.
                document.performEngineEdit("Change Raster Style", onError: {
                    editError = RasterDisplay.diagnostic(tableErrorMessage($0))
                }) { engine in
                    guard !document.isLocked else { throw EngineError.Failed(message: "Unlock this map to edit the raster.") }
                    return try engine.applyPreparedRasterStyle(layerId: id, prepared: prepared)
                }
            } catch {
                if ownsCurrentDocument, !Task.isCancelled, preparationID == requestID {
                    editError = RasterDisplay.diagnostic(tableErrorMessage(error))
                    retry &+= 1
                }
            }
            guard ownsCurrentDocument, !Task.isCancelled, preparationID == requestID else { return }
            if editError != nil {
                preparation = nil
                preparationID = nil
                saving = false
                return
            }
            let current = try? engine.rasterStyle(layerId: id)
            self.committed = current
            if let current, current != style { style = current }
            preparation = nil
            preparationID = nil
            saving = false
            clearPendingStyle()
        }
    }

    // An accepted keyboard field keeps the dock (and its typing Undo)
    // through preparation. A menu change alone should keep its overlay.
    private func retainNumericDraft() {
        if pendingStyle.isPending { presentation?.setPending(numericDraftID, true) }
    }

    private func clearPendingStyle() {
        presentation?.setPending(numericDraftID, false)
        pendingStyle.clear()
        if presentation?.pendingRasterID == layerID { presentation?.pendingRasterID = nil }
    }

    private func discardPendingStyle() {
        debounce?.cancel(); debounce = nil
        preparation?.cancel(); preparation = nil
        preparationID = nil
        saving = false
        style = committed
        editError = nil
        clearPendingStyle()
    }

    /// Read the style from the engine. Skipped when it is what this view last
    /// committed, so a settled edit does not reset a slider still being
    /// dragged; an outside change (undo) drops any edit not yet committed.
    private func load() {
        if editorID == nil { editorID = presentation?.editorID }
        guard ownsCurrentDocument else { return }
        do {
            guard document.state.layers.contains(where: { $0.id == layerID && $0.kind == "raster" }) else {
                preparation?.cancel()
                preparationID = nil
                saving = false
                editError = "Raster removed. Restore it with Undo or Redo, or discard this edit."
                return
            }
            effects = try EffectsTarget.layer(layerID).read(document.engine).effects
            effectsError = nil
        } catch {
            effects = []
            effectsError = RasterDisplay.diagnostic(tableErrorMessage(error))
        }
        let current = try? document.engine.rasterStyle(layerId: layerID)
        if committed != nil && current == committed { return }
        if committed == nil {
            ramps = document.engine.colorRamps()
            rampImages = Dictionary(uniqueKeysWithValues: ramps.map { ramp in
                (ramp.name, RampStrip.image(colors: ramp.stops.map(\.color)))
            })
        }
        discardPendingStyle()
        committed = current
        style = current
    }

    private var ownsCurrentDocument: Bool {
        guard let presentation else { return true }
        return presentation.acceptsEditor(editorID)
    }

    // The layer can stay selected across a source refresh, reprojection
    // or Save As. Never attach a late file read to a different source.
    private func loadInfo(_ key: ReadKey) async {
        let engine = document.engine
        let owner = engine.documentLifecycleControl()
        let result = await Task.detached(priority: .userInitiated) {
            Result { try engine.layerRasterInspection(layerId: key.id) }
        }.value
        guard !Task.isCancelled, key == readKey, !owner.isClosed(),
              owner.sharesHistoryWith(other: engine.documentLifecycleControl()) else { return }
        switch result {
        case .success(let inspection):
            source = inspection
            sourceError = nil
        case .failure(let error):
            source = nil
            sourceError = RasterDisplay.diagnostic(tableErrorMessage(error))
        }
    }
}

/// A ramp's colours as a horizontal strip: blended, or in equal steps.
private struct RampStrip: View {
    let colors: [Color]
    let stepped: Bool

    var body: some View {
        let stops = RasterOptions.stripStops(colorCount: colors.count, stepped: stepped)
        RoundedRectangle(cornerRadius: 2)
            .fill(LinearGradient(
                stops: stops.map { Gradient.Stop(color: colors[$0.index], location: $0.location) },
                startPoint: .leading, endPoint: .trailing))
            .overlay {
                RoundedRectangle(cornerRadius: 2).strokeBorder(.secondary.opacity(0.5), lineWidth: 0.5)
            }
    }

    /// The strip as a small image, for the ramp popup's items.
    @MainActor
    static func image(colors: [Color]) -> NSImage {
        let renderer = ImageRenderer(content: RampStrip(colors: colors, stepped: false).frame(width: 48, height: 10))
        renderer.scale = NSScreen.main?.backingScaleFactor ?? 2
        return renderer.nsImage ?? NSImage(size: NSSize(width: 48, height: 10))
    }
}
