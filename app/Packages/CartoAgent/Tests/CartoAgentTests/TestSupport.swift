// Better Cartography — proprietary, see app/LICENSE.
import CoreGraphics
import Foundation
import FoundationModels
import Synchronization
@testable import CartoAgent

/// A temporary directory removed by the awaited conversation scope, when present.
/// Other tests keep ordinary value-lifetime cleanup.
final class TemporaryDirectory: Sendable {
    let url: URL
    private let scoped: Bool

    init() throws {
        url = FileManager.default.temporaryDirectory.appending(path: "CartoAgentTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        scoped = ConversationFixtureScope.current != nil
        ConversationFixtureScope.current?.own(url)
    }

    deinit { if !scoped { try? FileManager.default.removeItem(at: url) } }
}

/// A read-only tool that counts its calls.
struct CountingTool: Tool {
    let counter = Counter()
    let name = "countLayers"
    let description = "Count the map's layers."

    @Generable
    struct Arguments {}

    func call(arguments: Arguments) async throws -> String {
        counter.increment()
        return "3 layers"
    }

    final class Counter: Sendable {
        private let value = Mutex(0)
        func increment() { value.withLock { $0 += 1 } }
        var count: Int { value.withLock { $0 } }
    }
}

enum Fixtures {
    static let textIdentity = ModelIdentity(reference: ModelReference(kind: .mlx, repo: "test/text"), runtime: "fake")
    static let visionIdentity = ModelIdentity(reference: ModelReference(kind: .mlx, repo: "test/vision"), runtime: "fake")

    static func textProvider(_ script: [FakeTurn], fragmentDelay: Duration = .zero) -> FakeModelProvider {
        FakeModelProvider(model: FakeLanguageModel(script: script, capabilities: [.toolCalling, .guidedGeneration],
                                                   fragmentDelay: fragmentDelay),
                          identity: textIdentity)
    }

    static func visionProvider(_ script: [FakeTurn]) -> FakeModelProvider {
        FakeModelProvider(model: FakeLanguageModel(script: script, capabilities: [.toolCalling, .guidedGeneration, .vision]),
                          identity: visionIdentity)
    }

    /// A 1×1 image for attachment segments.
    static func image() throws -> CGImage {
        guard let context = CGContext(data: nil, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                                      space: CGColorSpaceCreateDeviceRGB(),
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
              let image = context.makeImage() else { throw CocoaError(.featureUnsupported) }
        return image
    }

    static func text(_ id: String, _ content: String) -> Transcript.Segment {
        .text(Transcript.TextSegment(id: id, content: content))
    }

    /// instructions · prompt 1 · reasoning · tool call c1 · its output · response 1 ·
    /// prompt 2 (with an image) · response 2.
    static func conversation() throws -> Transcript {
        let call = Transcript.ToolCall(id: "c1", toolName: "countLayers", arguments: try GeneratedContent(json: "{}"))
        let image = Transcript.AttachmentSegment(id: "img1", content: .image(Transcript.ImageAttachment(try Self.image())), label: "map")
        return Transcript(entries: [
            .instructions(Transcript.Instructions(id: "i", segments: [text("i-s", "You help edit a map.")], toolDefinitions: [])),
            .prompt(Transcript.Prompt(id: "p1", segments: [text("p1-s", "How many layers are there?")])),
            .reasoning(Transcript.Reasoning(id: "r1", segments: [text("r1-s", "hidden thoughts")])),
            .toolCalls(Transcript.ToolCalls(id: "tc1", [call])),
            .toolOutput(Transcript.ToolOutput(id: "c1", toolName: "countLayers", segments: [text("o1-s", "3 layers")])),
            .response(Transcript.Response(id: "a1", segments: [text("a1-s", "There are three layers.")])),
            .prompt(Transcript.Prompt(id: "p2", segments: [text("p2-s", "What does this show?"), .attachment(image)])),
            .response(Transcript.Response(id: "a2", segments: [text("a2-s", "A world map.")])),
        ])
    }

    /// Collect every event of a handle.
    static func events(_ handle: GenerationHandle) async -> [GenerationEvent] {
        var events: [GenerationEvent] = []
        for await event in handle.events { events.append(event) }
        return events
    }
}

extension GenerationEvent {
    /// A comparable name for order assertions.
    var tag: String {
        switch self {
        case .started: "started"
        case .progress(let stage): "progress.\(stage)"
        case .partialText(let text): "text:\(text)"
        case .toolCalled(let name): "tool:\(name)"
        case .completed: "completed"
        case .canceled: "canceled"
        case .failed(let error): "failed:\(error)"
        }
    }
}
