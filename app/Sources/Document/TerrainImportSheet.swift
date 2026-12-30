// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

@MainActor @Observable
final class StudioElevationImport: StudioTerrainStage {
    var jobID: String? { importJobID }
    var hasPrivateResult: Bool { prepared != nil }
    func discardFromActivity() { stop() }

    let document: MapDocument
    /// The terrain layer whose DEM this sheet replaces (#318); `nil` imports
    /// a new layer. Replacing keeps the layer's grid, pipeline and settings,
    /// so only the source fields are shown.
    let replacing: String?
    var close: () -> Void = {}
    init(document: MapDocument, replacing: String? = nil) {
        self.document = document
        self.replacing = replacing
    }
    var conflicts: TerrainSourceConflicts?
    /// The source fields `conflicts` was listed for: Prepare needs a Check
    /// of the source as it is now.
    var checkedSource: [String]?
    var accepted: Set<String> = []
    var preparedSource: PreparedTerrainSource?
    var source = ""
    var remote = false
    var name = "Terrain"
    var band = "1"
    var sourceCRS = ""
    var unit = "detected"
    var processingCRS = ""
    var resolution = "30"
    var mapScale = "25000"
    var managed = true
    var pending: Bool {
        !source.isEmpty || remote || name != "Terrain" || band != "1" || !sourceCRS.isEmpty ||
            unit != "detected" || !processingCRS.isEmpty || resolution != "30" || mapScale != "25000" ||
            !managed || request.isLoading || prepared != nil
    }
    let request = MetadataRequest()
    var control: TerrainOperationControl?
    var importJobID: String?
    var info: TerrainSourceInfoSpec?
    var prepared: PreparedTerrainImport?
    var preparedConfiguration: [String]?
    var error: String?
    var operationName = ""
    var documentLocked = false
    var preparedRevision: UInt64?
    var preparedIncarnation: String?

    var address: String { source.trimmingCharacters(in: .whitespacesAndNewlines) }
    var sourceSpec: TerrainSourceSpec? {
        guard !address.isEmpty, let band = UInt32(band), band > 0 else { return nil }
        let assumedUnit: TerrainUnitSpec?
        switch unit {
        case "metres": assumedUnit = .metres
        case "feet": assumedUnit = .internationalFeet
        case "surveyFeet": assumedUnit = .usSurveyFeet
        default: assumedUnit = nil
        }
        let crs = sourceCRS.trimmingCharacters(in: .whitespacesAndNewlines)
        return TerrainSourceSpec(location: remote ? .https(url: address) : .linkedFile(path: address),
                                 band: band, assumeHorizontalCrs: crs.isEmpty ? nil : crs,
                                 assumeVerticalUnit: assumedUnit, attribution: "")
    }
    /// What the conflict list depends on: the candidate source.
    var sourceConfiguration: [String] { [source, String(remote), band, sourceCRS, unit] }
    var inspectionKey: [String]?
    var problem: String? {
        guard sourceSpec != nil else { return "Choose an elevation file and a positive band number." }
        guard ["detected", "metres", "feet", "surveyFeet"].contains(unit) else { return "Choose valid height units." }
        guard inspectionKey == sourceConfiguration, let info else { return "Inspect the current source to verify its height units." }
        if info.verticalUnit == .unknown { return "Choose height units and inspect the source again." }
        if processingCRS.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return "Enter a projected metric processing CRS." }
        guard let step = Double(resolution), step.isFinite, step > 0 else { return "Enter a positive cell size in metres." }
        guard let scale = Double(mapScale), scale.isFinite, scale > 0 else { return "Enter a positive map scale." }
        return nil
    }
    // Use the prepared snapshot, even if the source changed in place after
    // Inspect. This is a display choice only. The full engine report follows.
    var preparedBands: [String] {
        prepared?.summary().sourceDetails.filter { $0.hasPrefix("Band ") } ?? []
    }
    var status: String {
        if request.isLoading { return operationName }
        if let prepared {
            let grid = prepared.summary()
            return "\(grid.width ?? 0) × \(grid.height ?? 0) cells · Awaiting Add"
        }
        return info == nil ? "Set up import" : "Source inspected"
    }
    var canAdd: Bool {
        !documentLocked && !document.isLocked && !request.isLoading && prepared != nil &&
            preparedConfiguration == configuration && !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    var canPrepare: Bool {
        if replacing != nil {
            return sourceSpec != nil && !remote && conflicts != nil && checkedSource == sourceConfiguration
        }
        return problem == nil && !document.isLocked && !request.isLoading && prepared == nil
    }
    var configuration: [String] {
        [source, String(remote), band, sourceCRS, unit, processingCRS, resolution, mapScale, String(managed),
         accepted.sorted().joined(separator: ",")]
    }
    var title: String {
        guard let replacing else { return "Import Terrain" }
        let name = document.state.layers.first { $0.id == replacing }?.name ?? "terrain"
        return "Replace DEM of “\(name)”"
    }

    func invalidateChangedMap() {
        guard let preparedRevision else { return }
        if preparedRevision != document.engine.revision() || document.isLocked ||
            preparedIncarnation != document.engine.documentLifecycleControl().incarnationId() {
            invalidate()
            error = "The map changed. Inspect the elevation source, then Run again."
        }
    }

    func configured<T: Equatable>(_ binding: Binding<T>) -> Binding<T> {
        Binding(get: { binding.wrappedValue }, set: { value in
            guard value != binding.wrappedValue else { return }
            self.invalidate(keepingInfo: true)
            binding.wrappedValue = value
        })
    }
    /// A binding for a field of the candidate source: changing it also
    /// drops the conflict list and every acceptance, which were for the
    /// previous source, so a new source is checked before it is prepared.
    func candidate<T: Equatable>(_ binding: Binding<T>) -> Binding<T> {
        Binding(get: { binding.wrappedValue }, set: { value in
            guard value != binding.wrappedValue else { return }
            self.sourceChanged()
            binding.wrappedValue = value
        })
    }
    func sourceChanged() {
        invalidate()
        conflicts = nil
        checkedSource = nil
        accepted = []
    }
    func chooseFile() {
        let panel = NSOpenPanel()
        panel.title = "Choose Elevation Data"
        panel.message = "Choose a numeric GeoTIFF or VRT elevation source."
        panel.canChooseDirectories = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        sourceChanged()
        source = url.path
        name = url.deletingPathExtension().lastPathComponent
        if replacing != nil { checkConflicts() }
    }
    func invalidate(keepingInfo: Bool = false) {
        if let importJobID { _ = try? document.engine.cancelJob(jobId: importJobID) }
        importJobID = nil
        control?.cancel(); control = nil
        request.cancel(); prepared = nil; preparedConfiguration = nil; error = nil
        if !keepingInfo { info = nil; inspectionKey = nil }
        preparedSource = nil
        preparedRevision = nil; preparedIncarnation = nil
    }
    func checkConflicts() {
        guard let replacing, let sourceSpec else { return }
        do {
            let json = try document.engine.terrainSourceConflictsForSpecs(layerId: replacing, sources: [sourceSpec])
            let listed = try CatalogJSON.decode(TerrainSourceConflicts.self, from: json)
            // Keep only acceptances of blocking conflicts this source has.
            let blocking = Set(listed.conflicts.filter(\.blocking).map(\.code))
            if !accepted.isSubset(of: blocking) { invalidate() }
            accepted.formIntersection(blocking)
            conflicts = listed
            checkedSource = sourceConfiguration
            error = nil
        } catch {
            conflicts = nil
            checkedSource = nil
            self.error = CatalogText.message(error)
        }
    }
    func prepareReplacement() {
        guard let replacing, let sourceSpec, canPrepare else { return }
        invalidate()
        checkConflicts()
        // Only what the user accepted on the list now shown for this source.
        guard conflicts != nil, checkedSource == sourceConfiguration else { return }
        let accept = Array(accepted).sorted()
        do {
            let control = try TerrainOperationControl()
            self.control = control
            guard document.terrainRequests.register(request) else { return }
            let admission = try document.beginNativeEngineEdit()
            try document.engine.setTerrainWritable(writable: !document.isLocked)
            let operation = try document.engine.beginTerrainSourceReplacement(
                layerId: replacing,
                options: TerrainReplacementOptions(sources: [sourceSpec], fromLayerId: nil,
                                                   copyIntoMap: managed, accept: accept),
                control: control)
            let capturedConfiguration = configuration
            operationName = "Preparing the new elevation…"
            request.start(nativeAdmission: admission, cancelPreparation: { control.cancel() }, prepare: {
                try operation.prepare()
            }, apply: { [self] result in
                guard configuration == capturedConfiguration else { return }
                preparedSource = result
                preparedConfiguration = capturedConfiguration
            }, failure: { self.error = CatalogText.message($0) })
        } catch {
            admissionFailed(error)
        }
    }
    func admissionFailed(_ error: Error) {
        self.error = CatalogText.message(error)
    }
    func replace() {
        guard let preparedSource, !document.terrainRequests.isClosed else { return }
        guard preparedConfiguration == configuration else {
            invalidate()
            error = "The settings changed. Prepare the new elevation again."
            return
        }
        do {
            let admission = try document.beginNativeEngineEdit()
            defer { admission.finish() }
            try document.engine.setTerrainWritable(writable: !document.isLocked)
            let layer = try document.engine.commitPreparedTerrainSource(prepared: preparedSource)
            document.registerEngineUndo(actionName: "Replace DEM of “\(layer.name)”")
            document.changed()
            close()
        } catch { self.preparedSource = nil; self.error = CatalogText.message(error) }
    }
    @discardableResult func inspect() -> Task<Void, Never>? {
        guard let sourceSpec, !request.isLoading else { return nil }
        let key = sourceConfiguration
        invalidate()
        do {
            let control = try TerrainOperationControl()
            self.control = control
            guard document.terrainRequests.register(request) else { return nil }
            let engine = document.engine
            operationName = "Inspecting elevation…"
            return request.start(cancelPreparation: { control.cancel() }, prepare: {
                try engine.inspectTerrainSource(source: sourceSpec, control: control)
            }, apply: { [self] facts in
                guard key == sourceConfiguration else { return }
                info = facts
                inspectionKey = key
            }, failure: { self.error = tableErrorMessage($0) })
        } catch { self.error = tableErrorMessage(error); return nil }
    }
    @discardableResult func prepare() -> Task<Void, Never>? {
        guard replacing == nil, canPrepare, let sourceSpec, let resolution = Double(resolution), let scale = Double(mapScale) else { return nil }
        invalidate(keepingInfo: true)
        do {
            let control = try TerrainOperationControl()
            self.control = control
            guard document.terrainRequests.register(request) else { return nil }
            let admission = try document.beginNativeEngineEdit()
            try document.engine.setTerrainWritable(writable: !document.isLocked)
            preparedRevision = document.engine.revision()
            preparedIncarnation = document.engine.documentLifecycleControl().incarnationId()
            let operation = try document.engine.beginTerrainImport(options: TerrainImportOptions(
                sources: [sourceSpec], copyIntoMap: !remote && managed,
                processingCrs: processingCRS, resolutionM: resolution,
                mapScaleDenominator: scale, parentId: nil), control: control)
            let capturedConfiguration = configuration
            operationName = "Preparing elevation…"
            let jobID = operation.jobId()
            importJobID = jobID
            document.studioActivity.track(self, id: jobID)
            let engine = document.engine
            return request.start(nativeAdmission: admission, cancelPreparation: {
                _ = try? engine.cancelJob(jobId: jobID)
                control.cancel()
            }, prepare: {
                try operation.prepare()
            }, apply: { [self] result in
                invalidateChangedMap()
                guard preparedRevision != nil, configuration == capturedConfiguration else { return }
                info = nil
                inspectionKey = nil
                prepared = result
                preparedConfiguration = capturedConfiguration
            }, failure: { self.error = tableErrorMessage($0) })
        } catch { self.error = tableErrorMessage(error); return nil }
    }
    func add() {
        invalidateChangedMap()
        guard let prepared, !document.terrainRequests.isClosed else { return }
        guard preparedConfiguration == configuration else {
            invalidate()
            error = "The import settings changed. Inspect the elevation source, then Run again."
            return
        }
        guard canAdd else { return }
        do {
            let admission = try document.beginNativeEngineEdit()
            defer { admission.finish() }
            try document.engine.setTerrainWritable(writable: !document.isLocked)
            let layer = try document.engine.commitPreparedTerrain(prepared: prepared, name: name)
            importJobID = nil
            self.prepared = nil
            preparedRevision = nil
            document.registerEngineUndo(actionName: "Import “\(layer.name)”")
            document.changed()
            document.state.selectedLayerIDs = [layer.id]
            close()
        } catch { self.prepared = nil; self.error = error.localizedDescription }
    }
    func stop() {
        invalidate(keepingInfo: true)
        error = "Stopped waiting. No elevation was added."
    }
    func unitName(_ unit: TerrainUnitSpec) -> String {
        switch unit {
        case .metres: "metres"
        case .internationalFeet: "international feet"
        case .usSurveyFeet: "US survey feet"
        case .unknown: "unknown"
        }
    }
}

struct TerrainImportSheet: View {
    @State private var model: StudioElevationImport

    init(model: StudioElevationImport) { _model = State(initialValue: model) }

    init(document: MapDocument, replacing: String, close: @escaping () -> Void) {
        let model = StudioElevationImport(document: document, replacing: replacing)
        model.close = close
        _model = State(initialValue: model)
    }

    var body: some View {
        if model.replacing != nil { replacementBody } else { importBody }
    }

    /// Replace DEM (#318): the new source only; the layer's processing grid,
    /// pipeline and settings carry over. The engine lists the conflicts;
    /// each blocking one needs its own Accept toggle before Replace.
    private var replacementBody: some View {
        @Bindable var m = model
        return VStack(alignment: .leading, spacing: 12) {
            Text(model.title).font(.headline)
            Form {
                HStack {
                    TextField("Elevation file", text: model.candidate($m.source))
                    Button("Choose…", action: model.chooseFile)
                }
                TextField("Band", text: model.candidate($m.band))
                TextField("Source CRS override", text: model.candidate($m.sourceCRS), prompt: Text("Use detected CRS"))
                Picker("Height units", selection: model.candidate($m.unit)) {
                    Text("Use detected units").tag("detected")
                    Text("Metres").tag("metres")
                    Text("International feet").tag("feet")
                    Text("US survey feet").tag("surveyFeet")
                }
                Toggle("Copy elevation into map", isOn: model.configured($m.managed))
            }.disabled(model.request.isLoading)
            Text("The new DEM is prepared on this layer's processing grid. Relief settings, tone, tint, masks and the map scale are kept; generated contours stay as they are.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if let conflicts = model.conflicts { TerrainConflictList(conflicts: conflicts, accepted: model.configured($m.accepted)) }
            else if model.sourceSpec != nil {
                Text("Check the new DEM to see what it changes before preparing it.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let preparedSource = model.preparedSource {
                let summary = preparedSource.summary()
                Text("Ready: \(summary.sourceCount) source(s) on the \(summary.width ?? 0) × \(summary.height ?? 0) grid")
                    .font(.callout)
                ForEach(summary.diagnostics, id: \.self) { Text($0).font(.caption).foregroundStyle(.secondary) }
            }
            if let error = model.error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                if model.request.isLoading { ProgressView().controlSize(.small); Text(model.operationName) }
                Spacer()
                Button("Cancel") { model.invalidate(); model.close() }.keyboardShortcut(.cancelAction)
                Button("Check", action: model.checkConflicts).disabled(model.sourceSpec == nil || model.request.isLoading)
                Button("Prepare", action: model.prepareReplacement).disabled(!model.canPrepare || model.request.isLoading)
                Button("Replace", action: model.replace).keyboardShortcut(.defaultAction)
                    .disabled(model.preparedSource == nil || model.request.isLoading)
            }
        }
        .padding(24).frame(width: 590)
        .onDisappear { model.invalidate() }
    }

    private var importBody: some View {
        @Bindable var m = model
        return VStack(alignment: .leading, spacing: 12) {
            Form {
                Picker("Source", selection: model.candidate($m.remote)) {
                    Text("Local file").tag(false)
                    Text("HTTPS COG").tag(true)
                }.pickerStyle(.segmented)
                HStack {
                    TextField(model.remote ? "https://example.com/elevation.tif" : "Elevation file", text: model.candidate($m.source))
                    if !model.remote { Button("Choose…", action: model.chooseFile) }
                }
                TextField("Layer name", text: $m.name)
                TextField("Band", text: model.candidate($m.band))
                TextField("Source CRS override", text: model.candidate($m.sourceCRS), prompt: Text("Use detected CRS"))
                Picker("Height units", selection: model.candidate($m.unit)) {
                    Text("Use detected units").tag("detected")
                    Text("Metres").tag("metres")
                    Text("International feet").tag("feet")
                    Text("US survey feet").tag("surveyFeet")
                }
                if !model.remote {
                    Toggle("Copy elevation into map", isOn: model.configured($m.managed))
                    Text(model.managed
                         ? "The local DEM copy travels with the map package. Offline use also needs the recorded local PROJ resources."
                         : "Linked DEMs remain outside the package. Keep the exact file at its recorded path; Save As does not copy it.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else {
                    Text("Inspect and Run each access the remote source. Offline availability is not guaranteed.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Divider()
                TextField("Processing CRS", text: model.configured($m.processingCRS), prompt: Text("Projected metric CRS, e.g. EPSG:2056"))
                TextField("Cell size (metres)", text: model.configured($m.resolution))
                TextField("Map scale 1 :", text: model.configured($m.mapScale))
            }.disabled(model.request.isLoading || model.documentLocked)
            Text("The processing grid covers the source extent. Choose a projected CRS appropriate to this area. Unknown height units need an explicit choice.")
                .font(.caption).foregroundStyle(.secondary)
            if model.prepared != nil {
                let bands = model.preparedBands
                ForEach(bands.indices, id: \.self) { index in
                    Text(bands[index]).font(.callout).textSelection(.enabled)
                }
            } else if let info = model.info {
                VStack(alignment: .leading, spacing: 3) {
                    Text("\(info.driver) · \(info.width ?? 0) × \(info.height ?? 0) · band \(info.band)")
                    Text("Height units · \(model.unitName(info.verticalUnit)) · scale \(info.scale.formatted()), offset \(info.offset.formatted())")
                    Text(info.horizontalCrs ?? "Source CRS is unknown").lineLimit(2).textSelection(.enabled)
                    ForEach(info.warnings, id: \.self) { Text($0).foregroundStyle(.secondary) }
                }.font(.caption)
            }

        }
    }
}

extension MapDocument {
    @IBAction func importTerrain(_ sender: Any?) {
        (windowForSheet?.windowController as? MapWindowController)?.showProcessing(.importDEM)
    }
}
