// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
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

    private nonisolated static let packageDatabase = "data.duckdb"
    private nonisolated static let packageProject = "project.json"
    private nonisolated static let packageManifest = "manifest.json"
    private nonisolated static let carriedOver = ["assets", "cache", "preview.png"]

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
    }

    override func close() {
        super.close()
        try? FileManager.default.removeItem(at: workingDirectory)
    }

    // MARK: - Package I/O

    override func read(from fileWrapper: FileWrapper, ofType typeName: String) throws {
        guard let data = fileWrapper.fileWrappers?[Self.packageProject]?.regularFileContents,
              let json = String(data: data, encoding: .utf8)
        else { throw CocoaError(.fileReadCorruptFile) }
        try engine.loadProjectJson(json: json)
        if let db = fileWrapper.fileWrappers?[Self.packageDatabase]?.regularFileContents {
            try db.write(to: workingDatabase, options: .atomic)
            try engine.attachDatabase(path: workingDatabase.path)
        }
        // Reading may happen off the main thread; the UI mirror is main-actor only.
        let state = self.state
        let engine = self.engine
        Task { @MainActor in state.refresh(from: engine) }
    }

    override func fileWrapper(ofType typeName: String) throws -> FileWrapper {
        var children: [String: FileWrapper] = [
            Self.packageProject: FileWrapper(regularFileWithContents: Data(try engine.projectJson().utf8)),
            Self.packageManifest: FileWrapper(regularFileWithContents: Data(try engine.manifestJson().utf8)),
        ]

        let export = workingDirectory.appendingPathComponent("export-\(UUID().uuidString).duckdb")
        if try engine.exportDatabase(path: export.path) {
            children[Self.packageDatabase] = try FileWrapper(url: export, options: .immediate)
            try? FileManager.default.removeItem(at: export)
        }

        if let url = fileURL, let existing = try? FileWrapper(url: url, options: []) {
            for name in Self.carriedOver {
                if let wrapper = existing.fileWrappers?[name] { children[name] = wrapper }
            }
        }
        for dir in ["assets", "cache"] where children[dir] == nil {
            children[dir] = FileWrapper(directoryWithFileWrappers: [:])
        }
        return FileWrapper(directoryWithFileWrappers: children)
    }

    // MARK: - Actions

    @IBAction func importData(_ sender: Any?) {
        let panel = NSOpenPanel()
        panel.title = "Import Data"
        panel.message = "Choose a vector file (GeoJSON, GeoPackage, Shapefile, GeoParquet, FlatGeobuf, KML, GPX…)"
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = false
        panel.allowedContentTypes = Self.importableTypes
        guard panel.runModal() == .OK else { return }
        for url in panel.urls {
            importVector(at: url)
        }
    }

    func importVector(at url: URL) {
        do {
            let layer = try engine.importVector(path: url.path, name: nil)
            registerEngineUndo(actionName: "Import “\(layer.name)”")
            changed()
        } catch {
            presentError(error)
        }
    }

    /// Mirror one engine history step into `NSUndoManager`, so Edit › Undo,
    /// the dirty dot and autosave all work.
    func registerEngineUndo(actionName: String) {
        undoManager?.registerUndo(withTarget: self) { doc in
            _ = try? doc.engine.undo()
            doc.registerEngineRedo(actionName: actionName)
            doc.changed()
        }
        undoManager?.setActionName(actionName)
    }

    private func registerEngineRedo(actionName: String) {
        undoManager?.registerUndo(withTarget: self) { doc in
            _ = try? doc.engine.redo()
            doc.registerEngineUndo(actionName: actionName)
            doc.changed()
        }
        undoManager?.setActionName(actionName)
    }

    /// Call after any engine mutation.
    func changed() {
        state.refresh(from: engine)
    }

    private static let importableTypes: [UTType] = [
        .json, .commaSeparatedText,
        UTType(filenameExtension: "geojson"), UTType(filenameExtension: "gpkg"),
        UTType(filenameExtension: "shp"), UTType(filenameExtension: "parquet"),
        UTType(filenameExtension: "fgb"), UTType(filenameExtension: "kml"),
        UTType(filenameExtension: "gpx"), UTType(filenameExtension: "gml"),
    ].compactMap { $0 }
}
