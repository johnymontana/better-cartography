// Better Cartography — proprietary, see app/LICENSE.
#if !SPIKE_HOST_ONLY
import CartoEngine
#endif
import Foundation

/// The host start-up contract, as `app/Sources/App/main.swift` keeps it on
/// the Mac, in the order the engine requires:
///
/// 1. `initializeBundledRuntime(resourceDirectory:)`, before any `Engine`
///    exists or any other engine call is made. The directory holds `gdal/`
///    (GDAL's data files, `gdalvrt.xsd` among them) and `proj/proj.db`. The
///    Mac passes `Contents/Resources`; an iOS bundle is flat, so the spike
///    keeps the two directories under `EngineRuntime/` in the bundle and
///    passes that. The Mac calls it only when Info.plist sets
///    `CartoBundledRuntime` (a development Mac falls back to Homebrew). iOS
///    has no such fallback, so the spike's Info.plist always sets it and a
///    missing or unusable runtime stops the launch with the engine's message.
/// 2. The Mac then installs the process's native resource admission
///    (`AgentResources.startupCoordinator().installNativeResources()`, in
///    CartoAgent). The spike deliberately does not: that policy lives behind
///    the agent package. Without it the engine keeps the budget behaviour the
///    CLI has (`carto-terrain/src/resources.rs`): no host admission hook, and
///    the process terrain budget is created only by the first frame that
///    draws terrain.
/// 3. Per document, the Mac calls `Engine.setJobJournalDirectory(path: nil)`.
///    The spike runs no jobs and leaves the journal off.
enum EngineBootstrap {
    struct Outcome: Sendable {
        /// What the overlay says about the runtime.
        var summary: String
        /// The engine's refusal, when initialisation failed.
        var failure: String?
    }

    static let runtimeDirectoryName = "EngineRuntime"

    /// Call once, on the main thread, before anything else touches the engine.
    static func run(skip: Bool) -> Outcome {
        if skip {
            return Outcome(summary: "not initialised (--skip-runtime-init)")
        }
        guard Bundle.main.object(forInfoDictionaryKey: "CartoBundledRuntime") as? Bool == true else {
            return Outcome(summary: "not initialised (Info.plist has no CartoBundledRuntime)")
        }
        guard let directory = Bundle.main.resourceURL?
            .appending(path: runtimeDirectoryName, directoryHint: .isDirectory)
        else {
            let text = "the app bundle has no resource directory"
            return Outcome(summary: "FAILED: \(text)", failure: text)
        }
        // Written by scripts/stage-inputs.sh: where the files came from.
        let staged = (try? String(contentsOf: directory.appending(path: "STAGED.txt"), encoding: .utf8))?
            .split(whereSeparator: \.isNewline).first.map(String.init)
        let started = ContinuousClock.now
        do {
            try initializeBundledRuntime(resourceDirectory: directory.path)
            let took = Int((ContinuousClock.now - started) / .milliseconds(1))
            return Outcome(summary: "initialised from \(runtimeDirectoryName)/ in \(took) ms"
                + (staged.map { " (\($0))" } ?? ""))
        } catch {
            let text = engineMessage(error)
            return Outcome(summary: "FAILED: \(text)" + (staged.map { " (\($0))" } ?? ""), failure: text)
        }
    }
}

/// The engine's own words for an error it threw.
func engineMessage(_ error: any Error) -> String {
    if case let EngineError.Failed(text) = error { return text }
    if let failure = error as? SamplePackage.Failure { return failure.description }
    return String(describing: error)
}
