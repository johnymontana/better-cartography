// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import UniformTypeIdentifiers

/// One inspector reviews exactly one immutable source. A single file may
/// yield several layers, which the existing importer publishes atomically.
enum StudioLocalInput {
    enum Route: Equatable { case direct, inspect, separate, oneAtATime, unavailable }

    static let reviewFormats: Set<String> = [
        "gpkg", "gdb", "zip", "csv", "tsv", "xlsx", "gpx", "kml", "kmz", "parquet", "geoparquet"
    ]
    static let inspectable = reviewFormats.union(["geojson", "json", "shp", "tif", "tiff"])

    static func invalidFile(in urls: [URL]) -> URL? {
        urls.first { file in
            guard file.isFileURL, ["", "localhost"].contains(file.host?.lowercased() ?? "") else { return true }
            if file.pathExtension.lowercased() == "gdb" { return false }
            return file.hasDirectoryPath || (try? file.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true
        }
    }

    static func route(_ urls: [URL], inspect: Bool) -> Route {
        guard !urls.isEmpty, invalidFile(in: urls) == nil else { return .unavailable }
        guard urls.count == 1, let file = urls.first else {
            return !inspect && urls.allSatisfy { !reviewFormats.contains($0.pathExtension.lowercased()) }
                ? .separate : .oneAtATime
        }
        let ext = file.pathExtension.lowercased()
        if inspect { return inspectable.contains(ext) ? .inspect : .unavailable }
        return reviewFormats.contains(ext) ? .inspect : .direct
    }

    static func files(on pasteboard: NSPasteboard) -> [URL] {
        let urls = pasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
        // Do not silently import a subset of a mixed drop.
        guard urls.count == pasteboard.pasteboardItems?.count else { return [] }
        return urls
    }
}

/// Paired access for a chosen file or file geodatabase. A local URL may
/// already be readable without a security grant. No bookmark is persisted.
final class StudioFileAccess: Sendable {
    private let scoped: URL?
    init(_ url: URL) { scoped = url.startAccessingSecurityScopedResource() ? url : nil }
    deinit { scoped?.stopAccessingSecurityScopedResource() }
}

extension MapDocument {
    func chooseLocalInput(inspect: Bool, inProjectFolder: Bool = false) {
        guard mayPresentLocalInput else { return }
        let owner = engine.documentLifecycleControl()
        let panel = NSOpenPanel()
        panel.title = inspect ? "Inspect and Import Local Data" : "Import Data"
        panel.message = inspect
            ? "Choose a local file or .gdb folder. Review layers, fields and storage before adding anything."
            : "Copy a vector or link a raster directly. Packages, workbooks and tables open for review."
        panel.canChooseDirectories = true
        panel.canChooseFiles = true
        panel.allowsMultipleSelection = !inspect
        if inProjectFolder { panel.directoryURL = fileURL?.deletingLastPathComponent() }
        if !inspect {
            panel.allowedContentTypes = Self.importableTypes +
                StudioLocalInput.reviewFormats.sorted().compactMap { UTType(filenameExtension: $0) }
        }
        guard panel.runModal() == .OK, owner.incarnationId() == engine.documentLifecycleControl().incarnationId(),
              !owner.isClosed() else { return }
        receiveLocalInput(panel.urls, inspect: inspect)
    }

    private var mayPresentLocalInput: Bool {
        guard let host = windowForSheet?.windowController as? MapWindowController,
              host.inspector?.document === self, host.canChangeStudioPresentation() else { return false }
        return true
    }

    private var mayImportDirectly: Bool {
        guard !isLocked else {
            let alert = NSAlert()
            alert.messageText = "Unlock this map before importing data."
            if let window = windowForSheet { alert.beginSheetModal(for: window) }
            return false
        }
        return true
    }

    @discardableResult
    func receiveLocalInput(_ files: [URL], inspect: Bool) -> Bool {
        guard mayPresentLocalInput else { return false }
        switch StudioLocalInput.route(files, inspect: inspect) {
        case .direct:
            guard mayImportDirectly, let file = files.first else { return false }
            let scope = StudioFileAccess(file)
            return withExtendedLifetime(scope) { importFile(at: file) }
        case .inspect:
            guard let file = files.first else { return false }
            inspectLocalFile(file)
        case .separate:
            guard mayImportDirectly else { return false }
            // Legacy direct import publishes a job per file. Never offer
            // these as one atomic import or continue after a failed item.
            let owner = engine.documentLifecycleControl()
            for (index, file) in files.enumerated() {
                let alert = NSAlert()
                alert.messageText = "Import “\(file.lastPathComponent)”?"
                alert.informativeText = "File \(index + 1) of \(files.count). Files are imported separately. Stopping or a failed file keeps earlier imports."
                alert.addButton(withTitle: "Import")
                alert.addButton(withTitle: "Stop")
                guard alert.runModal() == .alertFirstButtonReturn, !owner.isClosed(),
                      owner.incarnationId() == engine.documentLifecycleControl().incarnationId(),
                      mayPresentLocalInput, mayImportDirectly else { return false }
                let scope = StudioFileAccess(file)
                let succeeded = withExtendedLifetime(scope) { importFile(at: file) }
                if !succeeded { return false }
            }
        case .oneAtATime:
            let alert = NSAlert()
            alert.messageText = "Choose one source at a time"
            alert.informativeText = "No files were imported. A single package can include multiple layers."
            if let window = windowForSheet { alert.beginSheetModal(for: window) }
            return false
        case .unavailable:
            let name = (StudioLocalInput.invalidFile(in: files) ?? files.first)?.lastPathComponent ?? "Selection"
            let alert = NSAlert()
            alert.messageText = "Can’t inspect \(name)"
            alert.informativeText = "Choose a supported local file. For other vector and raster formats, use File → Import Data."
            if let window = windowForSheet { alert.beginSheetModal(for: window) }
            return false
        }
        return true
    }
}
