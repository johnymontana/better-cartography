// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor
struct DocumentReadErrorTests {
    @Test func futureVersionReadExplainsFailureThroughAppKitWithoutChangingState() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let package = directory.appendingPathComponent("future-version.bcarto", isDirectory: true)
        try FileManager.default.createDirectory(at: package, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let projectURL = package.appendingPathComponent("project.json")
        let original = Data(#"{"schema_version":999}"#.utf8)
        try original.write(to: projectURL)

        let document = ProjectReadDocument()
        defer { document.close() }
        let previous = try document.engine.projectJson()
        let failure: NSError
        do {
            // NSDocument's inherited URL reader constructs a FileWrapper and
            // calls our override, as it does when opening a native package.
            try document.read(from: package, ofType: "com.bettercartography.bcarto.project")
            Issue.record("A future project version must not open")
            return
        } catch {
            failure = error as NSError
        }

        #expect(failure.domain == NSCocoaErrorDomain)
        #expect(failure.code == CocoaError.fileReadUnknown.rawValue)
        let reason = try #require(failure.localizedRecoverySuggestion)
        #expect(reason.contains("unsupported project schema version 999"))
        #expect(reason.contains("supported versions are 1–2"))
        #expect(failure.localizedFailureReason == nil)
        #expect(failure.userInfo[NSUnderlyingErrorKey] is EngineError)

        // A FailureReason assertion alone misses the original presentation bug:
        // AppKit uses recoverySuggestion for the actual alert's detail text.
        let alert = NSAlert(error: document.willPresentError(failure))
        #expect(alert.informativeText == reason)
        let presentation = alert.messageText + "\n" + alert.informativeText
        #expect(presentation.components(separatedBy: reason).count - 1 == 1)
        #expect(!alert.messageText.contains("EngineError"))
        #expect(!alert.informativeText.contains("EngineError"))
        #expect(try document.engine.projectJson() == previous)
        #expect(try Data(contentsOf: projectURL) == original)
        #expect(try FileManager.default.contentsOfDirectory(atPath: package.path) == ["project.json"])
    }

    @Test func cancellationAndExistingCocoaErrorsKeepTheirCodesAndDetails() {
        for code in [CocoaError.userCancelled, CocoaError.fileReadCorruptFile] {
            let original = NSError(domain: NSCocoaErrorDomain, code: code.rawValue, userInfo: [
                NSLocalizedFailureReasonErrorKey: "Original read explanation",
            ])
            let adapted = DocumentReadError.adapt(original) as NSError
            #expect(adapted === original)
            #expect(adapted.code == code.rawValue)
            #expect(adapted.localizedFailureReason == "Original read explanation")
        }
    }
}

/// Hostless NSDocument probe: exercise the same read-error boundary without
/// constructing the application's window, canvas or inspector controllers.
private final class ProjectReadDocument: NSDocument {
    let engine = Engine()

    override init() {
        super.init()
        engine.newProject(name: "Existing map")
    }

    override func read(from fileWrapper: FileWrapper, ofType typeName: String) throws {
        do {
            guard let bytes = fileWrapper.fileWrappers?["project.json"]?.regularFileContents,
                  let json = String(data: bytes, encoding: .utf8)
            else { throw CocoaError(.fileReadCorruptFile) }
            try engine.loadProjectJson(json: json)
        } catch {
            throw DocumentReadError.adapt(error)
        }
    }
}
