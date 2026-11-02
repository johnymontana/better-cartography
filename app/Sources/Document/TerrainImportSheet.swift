// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

struct TerrainImportSheet: View {
    let document: MapDocument
    /// The terrain layer whose DEM this sheet replaces (#318); `nil` imports
    /// a new layer. Replacing keeps the layer's grid, pipeline and settings,
    /// so only the source fields are shown.
    var replacing: String? = nil
    let close: () -> Void
    @State private var conflicts: TerrainSourceConflicts?
    /// The source fields `conflicts` was listed for: Prepare needs a Check
    /// of the source as it is now.
    @State private var checkedSource: [String]?
    @State private var accepted: Set<String> = []
    @State private var preparedSource: PreparedTerrainSource?
    @State private var source = ""
    @State private var remote = false
    @State private var name = "Terrain"
    @State private var band = "1"
    @State private var sourceCRS = ""
    @State private var unit = "detected"
    @State private var processingCRS = ""
    @State private var resolution = "30"
    @State private var mapScale = "25000"
    @State private var managed = true
    @State private var request = MetadataRequest()
    @State private var control: TerrainOperationControl?
    @State private var importJobID: String?
    @State private var info: TerrainSourceInfoSpec?
    @State private var prepared: PreparedTerrainImport?
    @State private var preparedConfiguration: [String]?
    @State private var error: String?
    @State private var operationName = ""
    @State private var documentLocked = false
    @State private var preparedRevision: UInt64?
    @State private var preparedIncarnation: String?

    private var address: String { source.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var sourceSpec: TerrainSourceSpec? {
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
    private var sourceConfiguration: [String] { [source, String(remote), band, sourceCRS, unit] }
    private var canPrepare: Bool {
        if replacing != nil {
            return sourceSpec != nil && !remote && conflicts != nil && checkedSource == sourceConfiguration
        }
        return sourceSpec != nil && !processingCRS.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (Double(resolution) ?? 0) > 0 && (Double(mapScale) ?? 0) > 0
    }
    private var configuration: [String] {
        [source, String(remote), band, sourceCRS, unit, processingCRS, resolution, mapScale, String(managed),
         accepted.sorted().joined(separator: ",")]
    }
    private var title: String {
        guard let replacing else { return "Import Terrain" }
        let name = document.state.layers.first { $0.id == replacing }?.name ?? "terrain"
        return "Replace DEM of “\(name)”"
    }

    var body: some View {
        if replacing != nil { replacementBody } else { importBody }
    }

    /// Replace DEM (#318): the new source only; the layer's processing grid,
    /// pipeline and settings carry over. The engine lists the conflicts;
    /// each blocking one needs its own Accept toggle before Replace.
    private var replacementBody: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(title).font(.headline)
            Form {
                HStack {
                    TextField("Elevation file", text: candidate($source))
                    Button("Choose…", action: chooseFile)
                }
                TextField("Band", text: candidate($band))
                TextField("Source CRS override", text: candidate($sourceCRS), prompt: Text("Use detected CRS"))
                Picker("Height units", selection: candidate($unit)) {
                    Text("Use detected units").tag("detected")
                    Text("Metres").tag("metres")
                    Text("International feet").tag("feet")
                    Text("US survey feet").tag("surveyFeet")
                }
                Toggle("Copy elevation into map", isOn: configured($managed))
            }.disabled(request.isLoading)
            Text("The new DEM is prepared on this layer's processing grid. Relief settings, tone, tint, masks and the map scale are kept; generated contours stay as they are.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if let conflicts { TerrainConflictList(conflicts: conflicts, accepted: configured($accepted)) }
            else if sourceSpec != nil {
                Text("Check the new DEM to see what it changes before preparing it.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let preparedSource {
                let summary = preparedSource.summary()
                Text("Ready: \(summary.sourceCount) source(s) on the \(summary.width ?? 0) × \(summary.height ?? 0) grid")
                    .font(.callout)
                ForEach(summary.diagnostics, id: \.self) { Text($0).font(.caption).foregroundStyle(.secondary) }
            }
            if let error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                if request.isLoading { ProgressView().controlSize(.small); Text(operationName) }
                Spacer()
                Button("Cancel") { invalidate(); close() }.keyboardShortcut(.cancelAction)
                Button("Check", action: checkConflicts).disabled(sourceSpec == nil || request.isLoading)
                Button("Prepare", action: prepareReplacement).disabled(!canPrepare || request.isLoading)
                Button("Replace", action: replace).keyboardShortcut(.defaultAction)
                    .disabled(preparedSource == nil || request.isLoading)
            }
        }
        .padding(24).frame(width: 590)
        .onDisappear { invalidate() }
    }

    private var importBody: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(title).font(.headline)
            Form {
                Picker("Source", selection: configured($remote)) {
                    Text("Local file").tag(false)
                    Text("HTTPS COG").tag(true)
                }.pickerStyle(.segmented)
                HStack {
                    TextField(remote ? "https://example.com/elevation.tif" : "Elevation file", text: configured($source))
                    if !remote { Button("Choose…", action: chooseFile) }
                }
                TextField("Layer name", text: $name)
                TextField("Band", text: configured($band))
                TextField("Source CRS override", text: configured($sourceCRS), prompt: Text("Use detected CRS"))
                Picker("Height units", selection: configured($unit)) {
                    Text("Use detected units").tag("detected")
                    Text("Metres").tag("metres")
                    Text("International feet").tag("feet")
                    Text("US survey feet").tag("surveyFeet")
                }
                if !remote {
                    Toggle("Copy elevation into map", isOn: configured($managed))
                    Text(managed
                         ? "The local DEM copy travels with the map package. Offline use also needs the recorded local PROJ resources."
                         : "Linked DEMs remain outside the package. Keep the exact file at its recorded path; Save As does not copy it.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else {
                    Text("Remote acquisition is not covered by the local-input offline contract.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Divider()
                TextField("Processing CRS", text: configured($processingCRS), prompt: Text("Projected metric CRS, e.g. EPSG:2056"))
                TextField("Cell size (metres)", text: configured($resolution))
                TextField("Map scale 1 :", text: configured($mapScale))
            }.disabled(request.isLoading || documentLocked)
            Text("The processing grid covers the source extent. Choose a projected CRS appropriate to this area. Unknown height units need an explicit choice.")
                .font(.caption).foregroundStyle(.secondary)
            if let info {
                VStack(alignment: .leading, spacing: 3) {
                    Text("\(info.driver) · \(info.width ?? 0) × \(info.height ?? 0) · band \(info.band)")
                    Text("Height units: \(unitName(info.verticalUnit)); scale \(info.scale.formatted()), offset \(info.offset.formatted())")
                    Text(info.horizontalCrs ?? "Source CRS is unknown").lineLimit(2).textSelection(.enabled)
                    ForEach(info.warnings, id: \.self) { Text($0).foregroundStyle(.secondary) }
                }.font(.caption)
            }
            if let prepared {
                let summary = prepared.summary()
                Text("Ready: \(summary.width ?? 0) × \(summary.height ?? 0) cells at \((summary.resolutionM ?? 0).formatted()) m")
                    .font(.callout)
                ForEach(summary.diagnostics, id: \.self) { Text($0).font(.caption).foregroundStyle(.secondary) }
            }
            if let error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                if request.isLoading { ProgressView().controlSize(.small); Text(operationName) }
                Spacer()
                if request.isLoading {
                    Button("Stop") { invalidate(); error = "Import stopped." }
                } else if prepared != nil {
                    Button("Discard", action: invalidate)
                }
                Button("Inspect", action: inspect).disabled(sourceSpec == nil || request.isLoading)
                Button("Run", action: prepare).disabled(documentLocked || !canPrepare || request.isLoading || prepared != nil)
                Button("Add to Map", action: add).keyboardShortcut(.defaultAction)
                    .disabled(documentLocked || prepared == nil || request.isLoading || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(18).frame(maxWidth: .infinity, alignment: .leading)
        .onChange(of: document.state.refreshGeneration) { invalidateChangedMap() }
        .onReceive(document.publisher(for: \.isLocked, options: [.initial, .new])) { locked in
            documentLocked = locked
            invalidateChangedMap()
        }
        .onDisappear { invalidate() }
    }

    private func invalidateChangedMap() {
        guard let preparedRevision else { return }
        if preparedRevision != document.engine.revision() || document.isLocked ||
            preparedIncarnation != document.engine.documentLifecycleControl().incarnationId() {
            invalidate()
            error = "The map changed. Run again to review the current result."
        }
    }

    private func configured<T: Equatable>(_ binding: Binding<T>) -> Binding<T> {
        Binding(get: { binding.wrappedValue }, set: { value in
            guard value != binding.wrappedValue else { return }
            invalidate()
            binding.wrappedValue = value
        })
    }
    /// A binding for a field of the candidate source: changing it also
    /// drops the conflict list and every acceptance, which were for the
    /// previous source, so a new source is checked before it is prepared.
    private func candidate<T: Equatable>(_ binding: Binding<T>) -> Binding<T> {
        Binding(get: { binding.wrappedValue }, set: { value in
            guard value != binding.wrappedValue else { return }
            sourceChanged()
            binding.wrappedValue = value
        })
    }
    private func sourceChanged() {
        invalidate()
        conflicts = nil
        checkedSource = nil
        accepted = []
    }
    private func chooseFile() {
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
    private func invalidate() {
        if let importJobID { _ = try? document.engine.cancelJob(jobId: importJobID) }
        importJobID = nil
        control?.cancel(); control = nil
        request.cancel(); prepared = nil; preparedConfiguration = nil; info = nil; error = nil
        preparedSource = nil
        preparedRevision = nil; preparedIncarnation = nil
    }
    private func checkConflicts() {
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
    private func prepareReplacement() {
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
            }, apply: { result in
                guard configuration == capturedConfiguration else { return }
                preparedSource = result
                preparedConfiguration = capturedConfiguration
            }, failure: { error = CatalogText.message($0) })
        } catch {
            admissionFailed(error)
        }
    }
    private func admissionFailed(_ error: Error) {
        self.error = CatalogText.message(error)
    }
    private func replace() {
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
    private func inspect() {
        guard let sourceSpec else { return }
        invalidate()
        do {
            let control = try TerrainOperationControl()
            self.control = control
            guard document.terrainRequests.register(request) else { return }
            let engine = document.engine
            operationName = "Inspecting elevation…"
            request.start(cancelPreparation: { control.cancel() }, prepare: {
                try engine.inspectTerrainSource(source: sourceSpec, control: control)
            }, apply: { info = $0 }, failure: { error = $0.localizedDescription })
        } catch { self.error = error.localizedDescription }
    }
    private func prepare() {
        guard let sourceSpec, let resolution = Double(resolution), let scale = Double(mapScale) else { return }
        invalidate()
        do {
            let control = try TerrainOperationControl()
            self.control = control
            guard document.terrainRequests.register(request) else { return }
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
            let engine = document.engine
            request.start(nativeAdmission: admission, cancelPreparation: {
                _ = try? engine.cancelJob(jobId: jobID)
                control.cancel()
            }, prepare: {
                try operation.prepare()
            }, apply: { result in
                invalidateChangedMap()
                guard preparedRevision != nil, configuration == capturedConfiguration else { return }
                prepared = result
                preparedConfiguration = capturedConfiguration
            }, failure: { error = $0.localizedDescription })
        } catch { self.error = error.localizedDescription }
    }
    private func add() {
        invalidateChangedMap()
        guard let prepared, !document.terrainRequests.isClosed else { return }
        guard preparedConfiguration == configuration else {
            invalidate()
            error = "The import settings changed. Prepare the elevation again."
            return
        }
        do {
            let admission = try document.beginNativeEngineEdit()
            defer { admission.finish() }
            try document.engine.setTerrainWritable(writable: !document.isLocked)
            let layer = try document.engine.commitPreparedTerrain(prepared: prepared, name: name)
            importJobID = nil
            document.registerEngineUndo(actionName: "Import “\(layer.name)”")
            document.changed()
            document.state.selectedLayerIDs = [layer.id]
            close()
        } catch { self.prepared = nil; self.error = error.localizedDescription }
    }
    private func unitName(_ unit: TerrainUnitSpec) -> String {
        switch unit {
        case .metres: "metres"
        case .internationalFeet: "international feet"
        case .usSurveyFeet: "US survey feet"
        case .unknown: "unknown"
        }
    }
}

extension MapDocument {
    @IBAction func importTerrain(_ sender: Any?) {
        (windowForSheet?.windowController as? MapWindowController)?.showProcessing(.importDEM)
    }
}
