// Better Cartography — proprietary, see app/LICENSE.
// Debug builds only, like its call site in MapDocument: the probe and its explicit
// download step (`ModelFetch`) are not compiled into a release build.
#if DEBUG
import CartoEngine
import Darwin
import Foundation
import FoundationModels

/// Integration evidence for #41, run from a debug build of the app:
///
///     Better Cartography -AgentProbe system|mlx-text|mlx-vision|mlx-small|all [-AgentProbePrepare YES] [-AgentProbeExit YES] <map.bcarto>
///
/// For each requested provider it records identity (model, resolved commit,
/// runtime, hardware, OS, app build), availability, load and warm-up times, a typed
/// read through `LayerListProbeTool` with structured output, first-visible and total
/// latency, cancel-mid-generation latency over five runs, whether an image prompt is
/// accepted, and a transcript handoff text → vision and text → system whose follow-up
/// must reuse the tool output without calling the tool again. It first tries a
/// loopback `connect()` and records the result, so a network-denied run carries its
/// own denial evidence.
///
/// Weights are only downloaded with `-AgentProbePrepare YES` (`ModelFetch`, through #42's
/// verified installer at the catalog's pinned commits); without it a missing model is
/// recorded as unavailable and nothing is fetched. MLX providers load the catalog's
/// pinned commit. `-AgentProbeModels <dir>` uses another store root. The log is
/// `ProbeLog.defaultDirectory/agent-probe-<timestamp>-<pid>.jsonl`, metadata only.
public enum ProviderProbe {
    @MainActor private static var started = false

    @MainActor public static func runIfRequested(engine: Engine) {
        let defaults = UserDefaults.standard
        guard let which = defaults.string(forKey: "AgentProbe"), !started else { return }
        started = true
        let prepare = defaults.bool(forKey: "AgentProbePrepare")
        let exitWhenDone = defaults.bool(forKey: "AgentProbeExit")
        Task.detached {
            await run(which: which, prepare: prepare, engine: engine)
            if exitWhenDone { await MainActor.run { exit(0) } }
        }
    }

    static let host = ModelIdentity(reference: ModelReference(kind: .system, repo: "probe.host"), runtime: "CartoAgent probe")

    static let instructions = "You help edit a map in Better Cartography. Use the tools to look at the map before answering."

    static func run(which: String, prepare: Bool, engine: Engine) async {
        // #325: the resource coordinator's probe (Probe/CoordinatorProbe.swift).
        if which == "coordinator" { await CoordinatorProbe.run(engine: engine); return }
        guard let log = try? ProbeLog() else { return }
        log.record(ProbeEntry(provider: host, event: "probe.start", detail: hostDetail().merging(["selection": which, "prepare": String(prepare)]) { $1 }))
        log.record(loopbackProbe())

        // `-AgentProbeModels <dir>` probes a store other than the default one.
        let store = UserDefaults.standard.string(forKey: "AgentProbeModels").map {
            LocalModelStore(rootDirectory: URL(filePath: $0, directoryHint: .isDirectory))
        } ?? LocalModelStore()
        let catalog = try? ModelCatalog.shipped()
        let wanted = selection(which)
        if wanted.isEmpty {
            log.record(ProbeEntry(provider: host, event: "probe.unknownSelection", ok: false, detail: ["selection": which]))
            return
        }
        let mlxReferences = wanted.compactMap { $0.kind == .mlx ? $0 : nil }
        if prepare, !mlxReferences.isEmpty {
            // #42: install through the verified installer; stage timings per entry.
            if let management = try? ModelManagement.live(store: store, unload: { _ in }) {
                for result in await ModelFetch.prepare(mlxReferences, management: management) {
                    let model = ModelIdentity(reference: result.reference, resolvedCommit: result.record?.commit,
                                              runtime: ProviderRuntime.mlxSwiftLM, weightsBytes: result.bytes)
                    let facts = ["bytes": String(result.bytes), "files": String(result.files),
                                 "commit": result.reference.revision ?? "", "entry": result.entryID ?? ""]
                    guard let record = result.record else {
                        log.record(ProbeEntry(provider: model, event: "install.failed", durationMs: result.totalMs, ok: false,
                                              detail: facts.merging(["error": result.terminal.map { "\($0)" } ?? "none"]) { $1 }))
                        continue
                    }
                    if result.terminal != nil {
                        log.record(ProbeEntry(provider: model, event: "install.download", durationMs: record.timings.downloadMs, ok: true, detail: facts))
                        log.record(ProbeEntry(provider: model, event: "install.verify", durationMs: record.timings.verificationMs, ok: true, detail: facts))
                    }
                    log.record(ProbeEntry(provider: model, event: "install.installed", durationMs: result.totalMs, ok: true,
                                          detail: facts.merging(["alreadyVerified": String(result.terminal == nil),
                                                                 "source": "\(record.source)"]) { $1 }))
                }
                _ = try? await management.setProfile(id: ModelProfile.defaultID)
            } else {
                log.record(ProbeEntry(provider: host, event: "install.failed", ok: false, detail: ["error": "catalog"]))
            }
        }
        // What the store holds for each catalog model, and the selected profile.
        let profileID = (try? ProfileStore(url: store.profileURL).load())?.id ?? "none"
        for reference in mlxReferences {
            guard let entry = catalog?.entry(repo: reference.repo) else { continue }
            let state = switch store.installState(for: entry) {
            case .missing: "missing"
            case .installing: "staged"
            case .installedUnverified: "installedUnverified"
            case .verified: "verified"
            }
            log.record(ProbeEntry(provider: ModelIdentity(reference: entry.reference, runtime: ProviderRuntime.mlxSwiftLM), event: "install.state",
                                  ok: state == "verified", detail: ["state": state, "profile": profileID, "commit": entry.commit]))
        }

        let layout = LayerListProbeTool.layers(of: engine)
        let image = renderImage(engine: engine)
        var outcomes: [Outcome] = []
        for reference in wanted {
            let provider: any AgentModelProvider = switch reference.kind {
            case .system: SystemModelProvider()
            case .mlx: MLXModelProvider(reference: catalog?.entry(repo: reference.repo)?.reference ?? reference,
                                        role: role(of: reference), store: store, catalogEntry: catalog?.entry(repo: reference.repo))
            }
            if let outcome = await probe(provider, engine: engine, layout: layout, image: image, log: log) {
                outcomes.append(outcome)
            }
        }
        await handoffs(outcomes, engine: engine, log: log)
        for outcome in outcomes { await outcome.provider.unload() }
        if let image { try? FileManager.default.removeItem(at: image) }
        log.record(ProbeEntry(provider: host, event: "probe.done", ok: true, detail: ["log": log.fileURL.lastPathComponent]))
    }

    static func selection(_ which: String) -> [ModelReference] {
        switch which {
        case "system": [TestSubjects.system]
        case "mlx-text": [TestSubjects.text]
        case "mlx-vision": [TestSubjects.vision]
        case "mlx-small": [TestSubjects.experimentalSmall]
        case "mlx-spike": [TestSubjects.spikeComparison]
        case "all": [TestSubjects.text, TestSubjects.vision, TestSubjects.system]
        default: []
        }
    }

    static func role(of reference: ModelReference) -> ModelRole {
        reference == TestSubjects.vision || reference == TestSubjects.experimentalSmall ? .vision : .text
    }

    /// A loaded provider and the transcript of its typed read.
    struct Outcome {
        let provider: any AgentModelProvider
        let typedRead: GenerationResult?
    }

    // MARK: - One provider

    static func probe(_ provider: any AgentModelProvider, engine: Engine, layout: LayerListProbeTool.LayerList,
                      image: URL?, log: ProbeLog) async -> Outcome? {
        let report = await provider.capabilityReport()
        log.record(ProbeEntry(provider: provider.identity, event: "provider.identity",
                              detail: ["role": provider.role.rawValue,
                                       "declared": describe(report.declared),
                                       "quantization": provider.identity.quantization ?? "-",
                                       "weightsBytes": provider.identity.weightsBytes.map(String.init) ?? "-"]))
        let availability = await provider.availability()
        log.record(ProbeEntry(provider: provider.identity, event: "provider.availability",
                              ok: availability == .available, detail: ["availability": describe(availability)]))
        guard availability == .available else { return nil }

        var start = ContinuousClock.now
        do {
            try await provider.load { _ in }
            log.record(ProbeEntry(provider: provider.identity, event: "provider.load", durationMs: start.duration(to: .now).milliseconds, ok: true))
            start = .now
            try await provider.warmUp()
            log.record(ProbeEntry(provider: provider.identity, event: "provider.warmUp", durationMs: start.duration(to: .now).milliseconds, ok: true))
        } catch {
            log.record(ProbeEntry(provider: provider.identity, event: "provider.load", durationMs: start.duration(to: .now).milliseconds,
                                  ok: false, detail: ["error": describe(ProviderError(error))]))
            return nil
        }

        // Typed read: the tool, then structured output checked against the engine.
        let tool = LayerListProbeTool(engine: engine)
        let typedRead = await complete(provider.generate(GenerationRequest(
            instructions: instructions,
            prompt: Prompt("What layers are in this map? Call listLayers, then return every layer with its id, name, kind, visibility and parent id exactly as the tool listed them."),
            tools: [tool], schema: LayerListProbeTool.LayerList.generationSchema)))
        var structuredOK = false
        switch typedRead {
        case .success(let result, let duration, _):
            let decoded = result.structured.flatMap { try? LayerListProbeTool.LayerList($0) }
            structuredOK = decoded != nil
            var detail = ProbeEntry.detail(of: result)
            detail["decoded"] = String(decoded != nil)
            detail["idsMatch"] = String(decoded.map { $0.layers.map(\.id) == layout.layers.map(\.id) } ?? false)
            detail["fieldsMatch"] = String(decoded == layout)
            if let decoded { detail["fieldMismatches"] = fieldMismatches(decoded, layout) }
            log.record(ProbeEntry(provider: provider.identity, event: "generation.typedRead", durationMs: duration.milliseconds,
                                  ok: result.toolCallNames.contains(tool.name) && decoded != nil, detail: detail))
        case .failure(let error, let duration):
            log.record(ProbeEntry(provider: provider.identity, event: "generation.typedRead", durationMs: duration.milliseconds,
                                  ok: false, detail: ["error": describe(error)]))
        }

        // Plain text: streaming behaviour and first-visible latency.
        let text = await complete(provider.generate(GenerationRequest(
            instructions: instructions, prompt: Prompt("Name three map projections, one per line."),
            options: GenerationOptions(maximumResponseTokens: 120))))
        var streams: Bool?
        var firstVisible: Duration?
        switch text {
        case .success(let result, let duration, let partials):
            streams = partials > 1
            firstVisible = result.firstVisibleOutput
            var detail = ProbeEntry.detail(of: result)
            detail["partialTextEvents"] = String(partials)
            log.record(ProbeEntry(provider: provider.identity, event: "generation.text", durationMs: duration.milliseconds, ok: true, detail: detail))
        case .failure(let error, let duration):
            log.record(ProbeEntry(provider: provider.identity, event: "generation.text", durationMs: duration.milliseconds,
                                  ok: false, detail: ["error": describe(error)]))
        }

        // Cancel mid-generation, five runs. `durationMs` is cancel() to the end of the
        // generation task; `recoveryMs` is a one-token generation started right after,
        // which waits for the runtime to be free again (MLX serializes generations).
        var latencies: [Duration] = []
        for run in 1...5 {
            let measured = await cancelLatency(provider)
            if let latency = measured.latency { latencies.append(latency) }
            let recoveryStart = ContinuousClock.now
            let recovery = await complete(provider.generate(GenerationRequest(
                prompt: Prompt("Reply with OK."), options: GenerationOptions(maximumResponseTokens: 1))))
            let recoveryMs = String(format: "%.1f", recoveryStart.duration(to: .now).milliseconds)
            log.record(ProbeEntry(provider: provider.identity, event: "generation.cancel", durationMs: measured.latency?.milliseconds,
                                  ok: measured.latency != nil,
                                  detail: ["run": String(run), "trigger": measured.trigger, "terminal": measured.terminal,
                                           "recoveryMs": recoveryMs, "recoveryOK": String(recovery.result != nil)]))
        }
        let medianCancel = latencies.sorted().dropFirst(latencies.count / 2).first

        // Image prompt.
        var imageAccepted: Bool?
        if let image {
            let imageRun = await complete(provider.generate(GenerationRequest(
                instructions: instructions,
                prompt: Prompt { "Describe this map image in one short sentence."; Attachment(imageURL: image) },
                options: GenerationOptions(maximumResponseTokens: 60))))
            switch imageRun {
            case .success(let result, let duration, _):
                imageAccepted = true
                log.record(ProbeEntry(provider: provider.identity, event: "generation.image", durationMs: duration.milliseconds,
                                      ok: true, detail: ProbeEntry.detail(of: result)))
            case .failure(let error, let duration):
                if case .capabilityMismatch = error { imageAccepted = false }
                log.record(ProbeEntry(provider: provider.identity, event: "generation.image", durationMs: duration.milliseconds,
                                      ok: false, detail: ["error": describe(error)]))
            }
        }

        let typedResult = typedRead.result
        if let measuring = provider as? any MeasurableProvider {
            measuring.recordMeasurement(MeasuredCapabilities(
                toolCallParsed: typedResult?.toolCallNames.contains(tool.name) ?? false,
                structuredOutput: structuredOK, imageAccepted: imageAccepted,
                firstVisibleOutput: firstVisible, cancelLatency: medianCancel))
        }
        log.record(ProbeEntry(provider: provider.identity, event: "provider.measured",
                              detail: ["streamsVisibleText": streams.map(String.init) ?? "unknown",
                                       "cancelMedianMs": medianCancel.map { String(format: "%.3f", $0.milliseconds) } ?? "-",
                                       "imageAccepted": imageAccepted.map(String.init) ?? "unknown"]))
        return Outcome(provider: provider, typedRead: typedResult)
    }

    // MARK: - Handoff

    /// text → vision and text → system: the follow-up must answer from the tool
    /// output already in the transcript, with no second tool call.
    static func handoffs(_ outcomes: [Outcome], engine: Engine, log: ProbeLog) async {
        guard let source = outcomes.first(where: { $0.provider.identity.reference == TestSubjects.text }),
              let transcript = source.typedRead?.transcript else { return }
        for target in outcomes where target.provider.identity.reference != TestSubjects.text {
            let declared = await target.provider.capabilityReport().declared
            let budget = ContextBudget(contextTokens: declared.contextTokens ?? 4096, reservedOutputTokens: 512)
            let plan: HandoffPlan
            do {
                plan = try ConversationHandoff.prepare(transcript: transcript, from: source.provider, to: target.provider,
                                                       budget: budget, inFlight: nil)
            } catch {
                log.record(ProbeEntry(provider: target.provider.identity, event: "handoff.prepare", ok: false, detail: ["error": describe(error)]))
                continue
            }
            let roundTrip = (try? JSONDecoder().decode(Transcript.self, from: JSONEncoder().encode(plan.transcript)))
                .map { ConversationHandoff.equivalent($0, plan.transcript) } ?? false
            let callIDs = plan.transcript.flatMap { entry -> [String] in
                if case .toolCalls(let calls) = entry { return calls.map(\.id) }
                return []
            }
            let followUp = await complete(target.provider.generate(GenerationRequest(
                transcript: plan.transcript,
                prompt: Prompt("Using the layer list you already retrieved, which layers are hidden? Answer from that list without calling a tool."),
                tools: [LayerListProbeTool(engine: engine)], options: GenerationOptions(maximumResponseTokens: 200))))
            var detail = ["from": source.provider.identity.reference.repo,
                          "planEntries": plan.transcript.map(\.kindName).joined(separator: ","),
                          "dropped": String(plan.droppedEntryIDs.count),
                          "replacedAttachments": String(plan.replacedAttachmentIDs.count),
                          "estimate": "\(plan.estimate.tokens) \(plan.estimate.method.rawValue)",
                          "codableRoundTrip": String(roundTrip)]
            switch followUp {
            case .success(let result, let duration, _):
                let preserved = callIDs.allSatisfy { id in
                    result.transcript.contains { if case .toolCalls(let calls) = $0 { calls.contains { $0.id == id } } else { false } }
                }
                detail.merge(ProbeEntry.detail(of: result)) { $1 }
                detail["toolCallEntriesPreserved"] = String(preserved)
                detail["secondToolCall"] = String(!result.toolCallNames.isEmpty)
                log.record(ProbeEntry(provider: target.provider.identity, event: "handoff.followUp", durationMs: duration.milliseconds,
                                      ok: roundTrip && preserved && result.toolCallNames.isEmpty, detail: detail))
            case .failure(let error, let duration):
                detail["error"] = describe(error)
                log.record(ProbeEntry(provider: target.provider.identity, event: "handoff.followUp", durationMs: duration.milliseconds,
                                      ok: false, detail: detail))
            }
        }
    }

    // MARK: - Running generations

    enum Run {
        case success(GenerationResult, Duration, partialTexts: Int)
        case failure(ProviderError, Duration)

        var result: GenerationResult? {
            if case .success(let result, _, _) = self { result } else { nil }
        }
    }

    static func complete(_ handle: GenerationHandle) async -> Run {
        let start = ContinuousClock.now
        var partials = 0
        for await event in handle.events {
            switch event {
            case .partialText: partials += 1
            case .completed(let result):
                return .success(result, start.duration(to: .now), partialTexts: partials)
            case .failed(let error): return .failure(error, start.duration(to: .now))
            case .canceled: return .failure(.generationFailed("canceled"), start.duration(to: .now))
            default: break
            }
        }
        return .failure(.generationFailed("no terminal event"), start.duration(to: .now))
    }

    /// Start a long answer, cancel at the first visible text (or after 2 s for a
    /// model that does not stream), and return the reported latency.
    static func cancelLatency(_ provider: any AgentModelProvider) async -> (latency: Duration?, trigger: String, terminal: String) {
        let handle = provider.generate(GenerationRequest(
            instructions: instructions,
            prompt: Prompt("Write a detailed 500-word essay about the history of map projections."),
            options: GenerationOptions(maximumResponseTokens: 800)))
        let timer = Task {
            try await Task.sleep(for: .seconds(2))
            handle.cancel()
        }
        defer { timer.cancel() }
        var trigger = "timer"
        for await event in handle.events {
            switch event {
            case .partialText:
                if trigger == "timer" { trigger = "firstText" }
                handle.cancel()
            case .canceled(let latency): return (latency, trigger, "canceled")
            case .completed: return (nil, trigger, "completed")
            case .failed(let error): return (nil, trigger, "failed: \(describe(error))")
            default: break
            }
        }
        return (nil, trigger, "none")
    }

    // MARK: - Evidence helpers

    /// Which fields of the structured layer list differ from the engine's, as
    /// "field:count" (names only, no values).
    static func fieldMismatches(_ decoded: LayerListProbeTool.LayerList, _ expected: LayerListProbeTool.LayerList) -> String {
        guard decoded.layers.count == expected.layers.count else {
            return "count:\(decoded.layers.count)/\(expected.layers.count)"
        }
        var counts: [String: Int] = [:]
        for (got, want) in zip(decoded.layers, expected.layers) {
            if got.id != want.id { counts["id", default: 0] += 1 }
            if got.name != want.name { counts["name", default: 0] += 1 }
            if got.kind != want.kind { counts["kind", default: 0] += 1 }
            if got.visible != want.visible { counts["visible", default: 0] += 1 }
            if (got.parentId ?? "") != (want.parentId ?? "") { counts["parentId", default: 0] += 1 }
            else if got.parentId != want.parentId { counts["parentIdEmptyForNull", default: 0] += 1 }
        }
        return counts.isEmpty ? "none" : counts.sorted { $0.key < $1.key }.map { "\($0.key):\($0.value)" }.joined(separator: ",")
    }

    static func identity(of model: InstalledModel) -> ModelIdentity {
        ModelIdentity(reference: model.reference, resolvedCommit: model.commit, runtime: ProviderRuntime.mlxSwiftLM, weightsBytes: model.bytes)
    }

    static func hostDetail() -> [String: String] {
        let bundle = Bundle.main
        let version = bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "-"
        let build = bundle.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "-"
        return ["cpu": sysctlString("machdep.cpu.brand_string") ?? "-",
                "memoryBytes": sysctlInt("hw.memsize").map(String.init) ?? "-",
                "os": ProcessInfo.processInfo.operatingSystemVersionString,
                "app": "\(bundle.bundleIdentifier ?? "-") \(version) (\(build))",
                "runtimes": "\(ProviderRuntime.foundationModels); \(ProviderRuntime.mlxSwiftLM)"]
    }

    static func sysctlString(_ name: String) -> String? {
        var size = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 0 else { return nil }
        var buffer = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &buffer, &size, nil, 0) == 0 else { return nil }
        return String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }

    static func sysctlInt(_ name: String) -> Int64? {
        var value: Int64 = 0
        var size = MemoryLayout<Int64>.size
        guard sysctlbyname(name, &value, &size, nil, 0) == 0 else { return nil }
        return value
    }

    /// A TCP connect to 127.0.0.1:9. Allowed, it is refused (`ECONNREFUSED`); under a
    /// network-denying sandbox it fails with `EPERM` before leaving the process.
    static func loopbackProbe() -> ProbeEntry {
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else {
            return ProbeEntry(provider: host, event: "network.loopback", ok: false, detail: ["errno": errnoName(errno), "stage": "socket"])
        }
        defer { close(fd) }
        var address = sockaddr_in()
        address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        address.sin_family = sa_family_t(AF_INET)
        address.sin_port = in_port_t(9).bigEndian
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        let result = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        }
        let code = result == 0 ? 0 : errno
        return ProbeEntry(provider: host, event: "network.loopback", ok: true,
                          detail: ["errno": result == 0 ? "connected" : errnoName(code),
                                   "networkDenied": String(code == EPERM || code == EACCES)])
    }

    static func errnoName(_ code: Int32) -> String {
        switch code {
        case EPERM: "EPERM"
        case EACCES: "EACCES"
        case ECONNREFUSED: "ECONNREFUSED"
        default: "errno \(code)"
        }
    }

    static func renderImage(engine: Engine) -> URL? {
        guard let png = try? engine.renderPng(width: 512, height: 512) else { return nil }
        let url = FileManager.default.temporaryDirectory.appending(path: "agent-probe-\(UUID().uuidString).png")
        return (try? png.write(to: url)) != nil ? url : nil
    }

    static func describe(_ capabilities: ProviderCapabilities) -> String {
        var flags: [String] = []
        if capabilities.toolCalling { flags.append("toolCalling") }
        if capabilities.guidedGeneration { flags.append("guidedGeneration") }
        if capabilities.vision { flags.append("vision") }
        if capabilities.reasoning { flags.append("reasoning") }
        if let context = capabilities.contextTokens { flags.append("context=\(context)") }
        return flags.joined(separator: ",")
    }

    static func describe(_ availability: ProviderAvailability) -> String {
        switch availability {
        case .available: "available"
        case .busy: "busy"
        case .unavailable(.assetsMissing(_, let path)): "assetsMissing \(path)"
        case .unavailable(.assetsIncomplete(_, let missing)): "assetsIncomplete \(missing.joined(separator: ","))"
        case .unavailable(let reason): "\(reason)"
        }
    }

    static func describe(_ error: ProviderError) -> String {
        switch error {
        case .assetsMissing(_, let path): "assetsMissing \(path)"
        case .assetsIncomplete(_, let missing): "assetsIncomplete \(missing.joined(separator: ","))"
        default: "\(error)"
        }
    }
}
#endif
