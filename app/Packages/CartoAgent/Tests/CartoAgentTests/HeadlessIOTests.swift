// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

@Suite struct HeadlessIOTests {
    @Test func decoderAcknowledgesStopBeforeConsumerRuns() async throws {
        let pipe = Pipe(), stopped = Mutex(false)
        let stream = HeadlessInput.requests(from: pipe.fileHandleForReading) { stopped.withLock { $0 = true } }
        try pipe.fileHandleForWriting.write(contentsOf: Data(#"{"protocol":1,"type":"stop"}"#.utf8) + Data([10]))
        let deadline = ContinuousClock.now + .seconds(2)
        while !stopped.withLock({ $0 }),ContinuousClock.now < deadline { await Task.yield() }
        guard stopped.withLock({ $0 }) else {
            try pipe.fileHandleForWriting.close()
            Issue.record("A short request must be delivered while the peer keeps stdin open")
            return
        }
        var iterator = stream.makeAsyncIterator()
        #expect(try await iterator.next() == .stop)
        #expect(stopped.withLock { $0 })
        try pipe.fileHandleForWriting.close()
        #expect(try await iterator.next() == nil)
    }

    @Test func malformedAndTruncatedInputRevokeWorkAndFail() async throws {
        for bytes in [Data("not-json\n".utf8), Data(#"{"protocol":1,"type":"stop"}"#.utf8)] {
            let pipe = Pipe(), stopped = Mutex(false)
            let stream = HeadlessInput.requests(from: pipe.fileHandleForReading) { stopped.withLock { $0 = true } }
            try pipe.fileHandleForWriting.write(contentsOf: bytes)
            try pipe.fileHandleForWriting.close()
            do {
                for try await _ in stream { }
                Issue.record("malformed input must fail")
            } catch { #expect(stopped.withLock { $0 }) }
        }
    }

    @Test func outputIsVersionedAndRejectsAnOversizedRecordBeforeWriting() throws {
        let directory = try TemporaryDirectory()
        let url = directory.url.appending(path: "protocol.jsonl")
        #expect(FileManager.default.createFile(atPath: url.path, contents: nil))
        let handle = try FileHandle(forWritingTo: url)
        let output = HeadlessOutput(file: handle)
        try output.send(HeadlessMessage(type: "ready", fields: ["document_id":.string("test-document")]))
        #expect(throws: HeadlessProtocolError.lineTooLarge) {
            try output.send(HeadlessMessage(type: "event", fields: ["unexpected":.string(String(repeating: "x", count: HeadlessRequest.maxLineBytes))]))
        }
        try handle.close()
        let written = try String(contentsOf: url, encoding: .utf8)
        #expect(written.split(separator: "\n").count == 1)
        #expect(try JSONValue.parse(written)["protocol"] == .integer(1))
    }

    @Test func aSaturatedInputQueueRevokesWorkInsteadOfDroppingAnInstruction() async throws {
        let pipe = Pipe(), stopped = Mutex(false)
        let stream = HeadlessInput.requests(from: pipe.fileHandleForReading) { stopped.withLock { $0 = true } }
        let instructions = (0..<9).map { index in
            JSONValue.object(["protocol":.integer(1), "type":.string("turn"), "index":.integer(Int64(index)), "turn":.object([:])]).jsonText + "\n"
        }.joined()
        try pipe.fileHandleForWriting.write(contentsOf: Data(instructions.utf8))
        try pipe.fileHandleForWriting.close()
        let deadline = ContinuousClock.now + .seconds(2)
        while !stopped.withLock({ $0 }), ContinuousClock.now < deadline { await Task.yield() }
        #expect(stopped.withLock { $0 })
        do {
            for try await _ in stream { }
            Issue.record("overflow must fail")
        } catch { #expect(error as? HeadlessProtocolError == .queueOverflow) }
    }
}
