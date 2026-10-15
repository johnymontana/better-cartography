// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Darwin
import Synchronization

/// A dedicated blocking stdin reader. Stop is acknowledged at decode time,
/// even while the actor is opening a fixture or awaiting an entered native call.
/// The bounded queue fails on overflow rather than silently losing a user turn.
public enum HeadlessInput {
    public static func requests(from file: FileHandle, onStop: @escaping @Sendable () -> Void) -> AsyncThrowingStream<HeadlessRequest, any Error> {
        let (stream, continuation) = AsyncThrowingStream.makeStream(of: HeadlessRequest.self, bufferingPolicy: .bufferingOldest(8))
        let worker = Thread {
            var framer = HeadlessJSONLFramer()
            do {
                // FileHandle.read(upToCount:) can wait to fill its requested
                // length on a pipe. One short JSONL request must be delivered
                // while stdin remains open, before the peer waits for ready.
                while let bytes = try readChunk(from: file) {
                    for line in try framer.append(bytes) {
                        let request = try HeadlessRequest.decode(line)
                        if request == .stop { onStop() }
                        switch continuation.yield(request) {
                        case .enqueued: break
                        case .dropped: throw HeadlessProtocolError.queueOverflow
                        case .terminated: return
                        @unknown default: throw HeadlessProtocolError.queueOverflow
                        }
                    }
                }
                try framer.finish()
                continuation.finish()
            } catch {
                onStop()
                continuation.finish(throwing: error)
            }
        }
        worker.name = "headless-ipc-reader"
        worker.start()
        return stream
    }

    private static func readChunk(from file: FileHandle) throws -> Data? {
        var buffer = [UInt8](repeating:0,count:64 * 1_024)
        while true {
            let count = buffer.withUnsafeMutableBytes { Darwin.read(file.fileDescriptor,$0.baseAddress,$0.count) }
            if count > 0 { return Data(buffer.prefix(count)) }
            if count == 0 { return nil }
            if errno == EINTR { continue }
            throw POSIXError(POSIXErrorCode(rawValue:errno) ?? .EIO)
        }
    }
}

/// Serial, bounded protocol output. Callers choose already-redacted event fields;
/// this writer never reads transcripts, prompts, or model argument/result bodies.
public final class HeadlessOutput: Sendable {
    public static let maximumBytes = 8 << 20
    public static let maximumMessages = 20_000
    private struct State { var bytes = 0; var messages = 0 }
    private let state = Mutex(State())
    private let file: FileHandle
    public init(file: FileHandle) { self.file = file }

    public func send(_ message: HeadlessMessage) throws {
        let data = Data(message.jsonLine.utf8)
        guard data.count <= HeadlessRequest.maxLineBytes else { throw HeadlessProtocolError.lineTooLarge }
        try state.withLock { state in
            guard state.messages < Self.maximumMessages, state.bytes + data.count <= Self.maximumBytes else {
                throw HeadlessProtocolError.outputLimit
            }
            try file.write(contentsOf: data)
            state.messages += 1
            state.bytes += data.count
        }
    }
}
