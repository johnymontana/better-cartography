// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// The handles own the engine's private feature data until publication or discard.
enum TerrainVectorRecipe {
    case surface(TerrainSurfaceOptions)
    case contours(ContourOptions)
    case classes(ClassOptions)

    fileprivate func worker(engine: Engine, control: TerrainOperationControl) throws -> (jobID: String, prepare: @Sendable () throws -> PreparedTerrainVectors) {
        switch self {
        case .surface(let options):
            let operation = try engine.beginTerrainSurface(options: options, control: control)
            return (operation.jobId(), {
                let result = try operation.prepare()
                return .surface(result, try result.preview())
            })
        case .contours(let options):
            let operation = try engine.beginContours(options: options, control: control)
            return (operation.jobId(), { .contours(try operation.prepare()) })
        case .classes(let options):
            let operation = try engine.beginClasses(options: options, control: control)
            return (operation.jobId(), { .classes(try operation.prepare()) })
        }
    }
}

private enum PreparedTerrainVectors: Sendable {
    case surface(PreparedTerrainSurface, TerrainSurfacePreview)
    case contours(PreparedContours)
    case classes(PreparedClasses)

    var featureCount: UInt64 {
        switch self {
        case .surface(_, let preview): preview.contourCount
        case .contours(let value): value.featureCount()
        case .classes(let value): value.featureCount()
        }
    }

    func commit(engine: Engine, admission: NativeEditAdmission, name: String) throws -> LayerSummary {
        switch self {
        case .surface(let value, _): try engine.commitPreparedTerrainSurfaceNative(admission: admission, prepared: value, name: name)
        case .contours(let value): try engine.commitPreparedContoursNative(admission: admission, prepared: value, name: name)
        case .classes(let value): try engine.commitPreparedClassesNative(admission: admission, prepared: value, name: name)
        }
    }
}

@MainActor @Observable
final class TerrainVectorRecipeRun {
    let request: MetadataRequest
    private var result: PreparedTerrainVectors?
    /// Kept after preparation so discarding a reviewed result also retires
    /// its engine job, which stays open until the one-use handle is committed.
    private var stopJob: (@Sendable () -> Void)?
    private var history: DocumentLifecycleControl?
    private var revision: UInt64?
    private(set) var message: String?
    var featureCount: UInt64? { result?.featureCount }
    var surfacePreview: TerrainSurfacePreview? {
        guard case .surface(_, let preview) = result else { return nil }
        return preview
    }
    private(set) var jobID: String?

    init(request: MetadataRequest = MetadataRequest()) { self.request = request }

    /// Invalidate on the field write, including a change back to the original
    /// value. A late worker is prevented from publishing by MetadataRequest.
    func input<T: Equatable>(_ binding: Binding<T>) -> Binding<T> {
        Binding(get: { binding.wrappedValue }, set: { value in
            guard binding.wrappedValue != value else { return }
            if self.stopJob != nil { self.discard("Parameters changed. Run again to review the updated result.") }
            binding.wrappedValue = value
        })
    }

    func discard(_ message: String? = nil) {
        if request.isLoading { request.cancel() } else { stopJob?() }
        result = nil
        jobID = nil
        stopJob = nil
        history = nil
        revision = nil
        self.message = message
    }

    /// A stage belongs to the map that prepared it. Also check inside Add
    /// before the engine consumes the one-use handle, regardless of UI refresh.
    func documentChanged(_ document: MapDocument) {
        guard let history, let revision else { return }
        if document.isLocked || history.isClosed() || history.incarnationId() != document.engine.documentLifecycleControl().incarnationId()
            || document.engine.revision() != revision {
            discard("The map changed. Run again to review a result for the current map.")
        }
    }

    @discardableResult
    func run(_ recipe: TerrainVectorRecipe, in document: MapDocument) -> Task<Void, Never>? {
        discard()
        guard !document.isLocked, document.terrainRequests.register(request) else { return nil }
        do {
            let history = document.engine.documentLifecycleControl()
            let admission = try document.beginNativeEngineEdit(expectedHistory: history)
            let control = try TerrainOperationControl()
            self.history = history
            revision = document.engine.revision()
            try document.engine.setTerrainWritable(writable: !document.isLocked)
            let engine = document.engine
            let (jobID, prepare) = try recipe.worker(engine: engine, control: control)
            let stop: @Sendable () -> Void = {
                _ = try? engine.cancelJob(jobId: jobID)
                control.cancel()
            }
            self.jobID = jobID
            document.studioActivity.track(self, id: jobID)
            stopJob = stop
            return request.start(nativeAdmission: admission, cancelPreparation: stop, prepare: prepare, apply: { result in
                self.documentChanged(document)
                if self.stopJob != nil { self.result = result }
            }, failure: { self.discard(tableErrorMessage($0)) })
        } catch {
            discard(tableErrorMessage(error))
            return nil
        }
    }

    @discardableResult
    func add(to document: MapDocument, name: String, action: String) -> Bool {
        documentChanged(document)
        guard let result, let history, !document.terrainRequests.isClosed else { return false }
        do {
            let admission = try document.beginNativeEngineEdit(expectedHistory: history)
            defer { admission.finish() }
            try document.engine.setTerrainWritable(writable: !document.isLocked)
            let layer = try result.commit(engine: document.engine, admission: admission, name: name)
            self.result = nil
            jobID = nil
            stopJob = nil
            self.history = nil
            revision = nil
            message = nil
            document.registerEngineUndo(actionName: action)
            document.changed()
            document.state.selectedLayerIDs = [layer.id]
            return true
        } catch {
            discard(tableErrorMessage(error))
            return false
        }
    }
}

struct TerrainVectorRecipeActions: View {
    let run: TerrainVectorRecipeRun
    let progress: String
    let replace: Bool
    let canRun: Bool
    let canAdd: Bool
    let start: () -> Void
    let add: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let message = run.message {
                TerrainDiagnosticsView(messages: [message], maximumHeight: 100)
            }
            if run.request.isLoading {
                HStack {
                    ProgressView().controlSize(.small)
                    Text(progress)
                    Button("Stop") { run.discard("Run stopped. The map has no changes from this run.") }
                }
            } else if let count = run.featureCount {
                Text("Staged result · \(count.formatted()) features")
                HStack {
                    Button("Discard") { run.discard() }
                    Button(replace ? "Replace" : "Add to Map", action: add)
                        .keyboardShortcut(.defaultAction).disabled(!canAdd)
                }
            } else {
                Text("Run to preview the feature count.").font(.caption).foregroundStyle(.secondary)
                Button("Run", action: start).keyboardShortcut(.defaultAction).disabled(!canRun)
            }
        }
    }
}
