// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

extension UTType {
    static let bcartoProject = UTType(exportedAs: "com.bettercartography.bcarto.project")
}

/// One `.bcarto` package. The engine owns the project model and its undo
/// history; this class adapts it to `NSDocument`.
///
/// Database handling: `NSDocument` writes packages atomically, which would
/// swap the on-disk `data.duckdb` out from under an open connection. So the
/// engine works on a copy in a per-document temporary directory and exports
/// it into the package on every save (ADR 0003).
final class MapDocument: NSDocument {
    let engine = Engine()
    let state = DocumentState()
    let pendingEdits = PendingDocumentEdits()

    /// Only one clipboard render at a time; closing the document discards
    /// its result even if the engine is still finishing the render.
    private var copySVGTask: Task<Void, Never>?
    override var fileURL: URL? {
        didSet { try? engine.setTileCacheDirectory(path: fileURL?.path) }
    }

    private nonisolated static let packageDatabase = "data.duckdb"
    private nonisolated static let packageProject = "project.json"
    private nonisolated static let packageManifest = "manifest.json"
    private nonisolated static let packageAssets = "assets"
    private nonisolated static let carriedOver = ["cache", "preview.png"]

    /// Per-document scratch directory holding the working copy of the database.
    private let workingDirectory: URL

    private nonisolated var workingDatabase: URL {
        workingDirectory.appendingPathComponent(Self.packageDatabase)
    }

    override init() {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("BetterCartography", isDirectory: true)
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        workingDirectory = dir
        super.init()
        engine.newProject(name: "Untitled Map")
        state.refresh(from: engine)
    }

    override class var autosavesInPlace: Bool { true }

    override func makeWindowControllers() {
        addWindowController(MapWindowController(document: self))
        #if DEBUG
        AgentSpike.runIfRequested(engine: engine)
        #endif
    }

    override func close() {
        copySVGTask?.cancel()
        super.close()
        try? FileManager.default.removeItem(at: workingDirectory)
    }

    // MARK: - Package I/O

    override func save(_ sender: Any?) {
        pendingEdits.flush()
        super.save(sender)
    }

    override func saveAs(_ sender: Any?) {
        pendingEdits.flush()
        super.saveAs(sender)
    }

    override func read(from fileWrapper: FileWrapper, ofType typeName: String) throws {
        do {
            guard let data = fileWrapper.fileWrappers?[Self.packageProject]?.regularFileContents,
                  let json = String(data: data, encoding: .utf8)
            else { throw CocoaError(.fileReadCorruptFile) }
            try engine.loadProjectJson(json: json)
            let children = fileWrapper.fileWrappers ?? [:]
            if let db = (children[Self.packageDatabase] ?? Self.legacyDatabase(in: children))?.regularFileContents {
                try db.write(to: workingDatabase, options: .atomic)
                try engine.attachDatabase(path: workingDatabase.path)
            } else if engine.listLayers().contains(where: { $0.kind == "vector" }) {
                // Opening the layers over an empty map would let the next
                // autosave write the package without its data.
                throw CocoaError(.fileReadCorruptFile, userInfo: [
                    NSLocalizedFailureReasonErrorKey: "The map’s data (\(Self.packageDatabase)) is missing from the package.",
                ])
            }
            // The engine keeps the assets (SVG markers) in memory and they are
            // written back on save; hidden files and folders are no assets.
            let assets = (children[Self.packageAssets]?.fileWrappers ?? [:]).compactMap { name, wrapper in
                wrapper.isRegularFile && !name.hasPrefix(".")
                    ? wrapper.regularFileContents.map { AssetFile(name: name, data: $0) } : nil
            }
            try engine.setAssets(files: assets)
            // Reading may happen off the main thread; the UI mirror is main-actor only.
            let state = self.state
            let engine = self.engine
            Task { @MainActor in state.refresh(from: engine) }
        } catch {
            throw DocumentReadError.adapt(error)
        }
    }

    override func fileWrapper(ofType typeName: String) throws -> FileWrapper {
        var children: [String: FileWrapper] = [
            Self.packageProject: FileWrapper(regularFileWithContents: Data(try engine.projectJson().utf8)),
            Self.packageManifest: FileWrapper(regularFileWithContents: Data(try engine.manifestJson().utf8)),
        ]

        let export = workingDirectory.appendingPathComponent("export-\(UUID().uuidString).duckdb")
        if try engine.exportDatabase(path: export.path) {
            let database = try FileWrapper(url: export, options: .immediate)
            // A child wrapper is written under its preferred filename, not its
            // dictionary key; without this the package holds `export-….duckdb`
            // and `read(from:)` finds no `data.duckdb`.
            database.preferredFilename = Self.packageDatabase
            children[Self.packageDatabase] = database
            try? FileManager.default.removeItem(at: export)
        }

        let existing = fileURL.flatMap { try? FileWrapper(url: $0, options: []) }
        if let existing {
            // The database too, when the engine had none to export: never
            // drop data the package already holds.
            for name in Self.carriedOver + [Self.packageDatabase] where children[name] == nil {
                if let wrapper = existing.fileWrappers?[name] { children[name] = wrapper }
            }
        }
        children[Self.packageAssets] = try assetsWrapper(keeping: existing?.fileWrappers?[Self.packageAssets])
        for dir in ["cache"] where children[dir] == nil {
            children[dir] = FileWrapper(directoryWithFileWrappers: [:])
        }
        return FileWrapper(directoryWithFileWrappers: children)
    }

    /// The package's `assets/`: the engine's assets, over whatever else the
    /// package's folder held (nothing is dropped).
    private nonisolated func assetsWrapper(keeping existing: FileWrapper?) throws -> FileWrapper {
        var files = existing?.fileWrappers ?? [:]
        for asset in engine.listAssets() {
            let file = FileWrapper(regularFileWithContents: try engine.assetData(name: asset.name))
            file.preferredFilename = asset.name
            files[asset.name] = file
        }
        return FileWrapper(directoryWithFileWrappers: files)
    }

    /// Builds before #142 wrote the database under its export name,
    /// `export-<UUID>.duckdb`; read such a package's database from there.
    private nonisolated static func legacyDatabase(in children: [String: FileWrapper]) -> FileWrapper? {
        let legacy = children.filter { $0.key.hasPrefix("export-") && $0.key.hasSuffix(".duckdb") }
        return legacy.count == 1 ? legacy.first?.value : nil
    }

    // MARK: - Actions

    @IBAction func importData(_ sender: Any?) {
        let panel = NSOpenPanel()
        panel.title = "Import Data"
        panel.message = "Choose vector data (GeoJSON, GeoPackage, Shapefile, GeoParquet, FlatGeobuf, KML, GPX…) "
            + "or a raster (GeoTIFF, JPEG 2000, ERDAS .img, VRT, NetCDF, ASCII grid, PNG or JPEG with a world file)"
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = false
        panel.allowedContentTypes = Self.importableTypes
        guard panel.runModal() == .OK else { return }
        for url in panel.urls {
            importFile(at: url)
        }
    }

    /// File › Import Symbol…: copy SVG symbols and PNG pattern tiles into
    /// the map's assets, where marker and pattern layers draw them. Not
    /// undoable (the style that uses a symbol is); marks the document edited
    /// so the package is saved with it.
    @IBAction func importSymbol(_ sender: Any?) {
        let panel = NSOpenPanel()
        panel.title = "Import Symbol"
        panel.message = "Choose SVG symbols or PNG pattern tiles"
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = false
        panel.allowedContentTypes = [.svg, .png]
        guard panel.runModal() == .OK else { return }
        var names: [String] = []
        for url in panel.urls {
            do {
                names.append(try engine.importAsset(path: url.path))
            } catch {
                presentEngineError(error, title: "“\(url.lastPathComponent)” couldn’t be imported.")
            }
        }
        guard !names.isEmpty else { return }
        updateChangeCount(.changeDone)
        let alert = NSAlert()
        alert.messageText = names.count == 1 ? "Imported “\(names[0])”" : "Imported \(names.count) symbols"
        alert.informativeText = "Add a Pattern symbol layer and enter the imported file name. "
            + "SVG files can also be used in SVG marker layers."
        if let window = windowForSheet {
            alert.beginSheetModal(for: window)
        } else {
            alert.runModal()
        }
    }

    /// Add a layer for the file: the engine tells a raster (read in place,
    /// by its path) from vector data (copied into the project database).
    func importFile(at url: URL) {
        do {
            let layer = try engine.importFile(path: url.path, name: nil)
            registerEngineUndo(actionName: "Import “\(layer.name)”")
            changed()
        } catch {
            presentError(error)
        }
    }

    /// Mirror one engine history step into `NSUndoManager`, so Edit › Undo,
    /// the dirty dot and autosave all work.
    func registerEngineUndo(actionName: String, changesSchema: Bool = false) {
        undoManager?.registerUndo(withTarget: self) { doc in
            _ = try? doc.engine.undo()
            doc.registerEngineRedo(actionName: actionName, changesSchema: changesSchema)
            if changesSchema { doc.state.schemas.reset() }
            doc.changed()
        }
        undoManager?.setActionName(actionName)
    }

    private func registerEngineRedo(actionName: String, changesSchema: Bool) {
        undoManager?.registerUndo(withTarget: self) { doc in
            _ = try? doc.engine.redo()
            doc.registerEngineUndo(actionName: actionName, changesSchema: changesSchema)
            if changesSchema { doc.state.schemas.reset() }
            doc.changed()
        }
        undoManager?.setActionName(actionName)
    }

    /// Call after any engine mutation.
    func changed() {
        state.refresh(from: engine)
    }

    /// Run one engine edit from the UI: `edit` returns whether it changed the
    /// project (the engine's `false` means no undo step was recorded). A
    /// change is mirrored into the undo manager as `actionName` and the UI
    /// refreshed; an engine error (e.g. “layer “Rivers” is locked”) is shown
    /// as a sheet. Calculator sheets can keep the error inline with `onError`.
    /// Schema edits invalidate SQL completion on apply, undo and redo.
    /// Returns whether the project changed.
    @discardableResult
    func performEngineEdit(_ actionName: String, changesSchema: Bool = false,
                           onError: ((Error) -> Void)? = nil, _ edit: (Engine) throws -> Bool) -> Bool {
        do {
            guard try edit(engine) else { return false }
            registerEngineUndo(actionName: actionName, changesSchema: changesSchema)
            if changesSchema { state.schemas.reset() }
            changed()
            return true
        } catch {
            if let onError { onError(error) }
            else { presentEngineError(error, title: "“\(actionName)” couldn’t be done.") }
            return false
        }
    }

    // MARK: - Export

    /// File › Export…: the export sheet on the document window, for the
    /// current view.
    @IBAction func exportMap(_ sender: Any?) {
        guard let presenter = windowForSheet?.contentViewController else { return }
        let runner = ExportRunner(
            engine: engine,
            documentName: exportName,
            directory: fileURL?.deletingLastPathComponent(),
            canvasSize: state.canvasSize)
        let sheet = NSHostingController(rootView: ExportSheet(runner: runner))
        sheet.sizingOptions = .preferredContentSize
        runner.host = sheet
        presenter.presentAsSheet(sheet)
    }

    /// The document's name without the package extension, for exported files.
    private var exportName: String {
        let name = displayName ?? "Map"
        return name.hasSuffix(".bcarto") ? String(name.dropLast(".bcarto".count)) : name
    }

    /// Edit › Copy as SVG: the current view at the canvas size, as SVG data
    /// and as plain text, so it pastes into drawing apps and text editors.
    /// Both start at `<svg`, without the file's XML declaration.
    @IBAction func copyAsSVG(_ sender: Any?) {
        guard copySVGTask == nil else { return }
        let size = state.canvasSize
        let width = UInt32(max(1, size.width.rounded()))
        let height = UInt32(max(1, size.height.rounded()))
        let options = SvgOptions(
            precision: 2, unit: .px, illustrator: false, linkPrefix: nil, outlineText: false, extent: nil)
        copySVGTask = Task { [weak self, engine] in
            defer { self?.copySVGTask = nil }
            do {
                let rendered = try await Task.detached(priority: .userInitiated) {
                    try engine.renderSvg(width: width, height: height, options: options).svg
                }.value
                guard !Task.isCancelled, self != nil else { return }
                let svg = ExportOptions.pasteboardSvg(rendered)
                let pasteboard = NSPasteboard.general
                pasteboard.clearContents()
                pasteboard.setData(Data(svg.utf8), forType: NSPasteboard.PasteboardType(UTType.svg.identifier))
                pasteboard.setString(svg, forType: .string)
            } catch {
                guard !Task.isCancelled else { return }
                self?.presentEngineError(error, title: "The map couldn’t be copied as SVG.")
            }
        }
    }

    // MARK: - Projection

    /// Map › Projection. Presets carry their CRS in `representedObject`;
    /// “Custom…” carries none and opens the picker on its Custom tab.
    @IBAction func setProjection(_ sender: Any?) {
        if let crs = (sender as? NSMenuItem)?.representedObject as? String {
            applyProjection(crs)
        } else {
            showProjectionPicker(tab: .custom)
        }
    }

    /// Map › Projection… (⇧⌘P): the projection picker, on its Browse tab.
    @IBAction func chooseProjection(_ sender: Any?) {
        showProjectionPicker(tab: .browse)
    }

    /// The engine validates the CRS and zooms to the data in one undo step.
    /// It returns `false`, with no undo step, when the map is already in that
    /// CRS (however it is spelled); on error nothing has changed and the
    /// message is shown as a sheet.
    private func applyProjection(_ crs: String) {
        performEngineEdit("Change Projection") { try $0.setCrs(crs: crs) }
    }

    private func showProjectionPicker(tab: ProjectionPickerModel.Tab) {
        guard let presenter = windowForSheet?.contentViewController else { return }
        let model = ProjectionPickerModel(
            engine: engine, currentCrs: state.crs, viewExtent: state.extent, tab: tab
        ) { [weak self] crs in
            self?.applyProjection(crs)
        }
        let sheet = NSHostingController(rootView: ProjectionPicker(model: model))
        sheet.sizingOptions = .preferredContentSize
        model.host = sheet
        presenter.presentAsSheet(sheet)
    }

    /// Present an engine error as a sheet on the document window, with the
    /// engine's message as the explanation.
    private func presentEngineError(_ error: Error, title: String) {
        let message = if case let EngineError.Failed(text) = error { text } else { error.localizedDescription }
        let presentable = NSError(domain: "com.bettercartography.engine", code: 1, userInfo: [
            NSLocalizedDescriptionKey: title,
            NSLocalizedRecoverySuggestionErrorKey: message,
        ])
        if let window = windowForSheet {
            presentError(presentable, modalFor: window, delegate: nil, didPresent: nil, contextInfo: nil)
        } else {
            presentError(presentable)
        }
    }

    /// Ticks the active projection in Map › Projection (“Custom…” when no
    /// preset matches); enables Export… and Copy as SVG only with layers to
    /// draw.
    override func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
        if menuItem.action == #selector(copyAsSVG(_:)) {
            return !state.layers.isEmpty && copySVGTask == nil
        }
        if menuItem.action == #selector(exportMap(_:)) {
            return !state.layers.isEmpty
        }
        guard menuItem.action == #selector(setProjection(_:)) else {
            return super.validateMenuItem(menuItem)
        }
        let current = state.crs
        if let crs = menuItem.representedObject as? String {
            menuItem.state = crs == current ? .on : .off
        } else {
            let isPreset = menuItem.menu?.items.contains { ($0.representedObject as? String) == current } ?? false
            menuItem.state = isPreset ? .off : .on
        }
        return true
    }

    private static let importableTypes: [UTType] = [
        .json, .commaSeparatedText,
        UTType(filenameExtension: "geojson"), UTType(filenameExtension: "gpkg"),
        UTType(filenameExtension: "shp"), UTType(filenameExtension: "parquet"),
        UTType(filenameExtension: "fgb"), UTType(filenameExtension: "kml"),
        UTType(filenameExtension: "gpx"), UTType(filenameExtension: "gml"),
    ].compactMap { $0 } + RasterOptions.rasterExtensions.compactMap { UTType(filenameExtension: $0) }
}
