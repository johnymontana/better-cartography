// Better Cartography — proprietary, see app/LICENSE.
import Darwin
import Foundation

/// Full-prompt and diagnostic artifacts are private before they become visible
/// at the chosen destination. All fallible preparation precedes final admission;
/// successful rename is the publication, with no later chmod/read claiming failure.
enum PrivateHistoryArtifact {
    static func write(_ data: Data, to destination: URL,
                      admitPublication: @Sendable () -> Bool) throws(ConversationStoreError) -> Int64 {
        guard destination.isFileURL, !destination.path.utf8.contains(0) else {
            throw .io(code: EINVAL, operation: "invalid history export destination")
        }
        let staging = destination.deletingLastPathComponent()
            .appendingPathComponent(".history-export-\(UUID())", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: staging) }
        do {
            try FileManager.default.createDirectory(at: staging, withIntermediateDirectories: false,
                                                     attributes: [.posixPermissions: 0o700])
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: staging.path)
        } catch {
            throw .io(code: Int32((error as NSError).code), operation: "prepare private history export directory")
        }
        let candidate = staging.appendingPathComponent("artifact")
        let descriptor = candidate.path.withCString {
            open($0, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, mode_t(0o600))
        }
        guard descriptor >= 0 else { throw .io(code: errno, operation: "create private history export candidate") }
        let handle = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
        do {
            guard fchmod(descriptor, mode_t(0o600)) == 0 else {
                throw ConversationStoreError.io(code: errno, operation: "protect private history export candidate")
            }
            try handle.write(contentsOf: data)
            try handle.synchronize()
            try handle.close()
        } catch {
            try? handle.close()
            if let error = error as? ConversationStoreError { throw error }
            throw .io(code: Int32((error as NSError).code), operation: "write private history export candidate")
        }
        guard admitPublication() else { throw .publicationRefused }
        let result = candidate.path.withCString { source in
            destination.path.withCString { target in Darwin.rename(source, target) }
        }
        guard result == 0 else { throw .io(code: errno, operation: "publish private history export") }
        return Int64(data.count)
    }
}
