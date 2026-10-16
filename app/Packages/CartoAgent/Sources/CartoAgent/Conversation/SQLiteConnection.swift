// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import SQLite3

/// One value bound to, or read from, a SQLite statement.
enum SQLValue: Sendable, Equatable {
    case null
    case integer(Int64)
    case real(Double)
    case text(String)
    case blob(Data)

    var int64: Int64? { if case .integer(let value) = self { value } else { nil } }
    var double: Double? {
        switch self {
        case .real(let value): value
        case .integer(let value): Double(value)
        default: nil
        }
    }
    var string: String? { if case .text(let value) = self { value } else { nil } }
    var data: Data? { if case .blob(let value) = self { value } else { nil } }
    var isNull: Bool { self == .null }

    static func optional(_ text: String?) -> SQLValue { text.map(SQLValue.text) ?? .null }
    static func optional(_ value: Int64?) -> SQLValue { value.map(SQLValue.integer) ?? .null }
    static func optional(_ value: UInt64?) -> SQLValue { value.map { .integer(Int64(bitPattern: $0)) } ?? .null }
    static func optional(_ date: Date?) -> SQLValue { date.map { .real($0.timeIntervalSince1970) } ?? .null }
    static func date(_ date: Date) -> SQLValue { .real(date.timeIntervalSince1970) }
}

/// One row of a query result, by column name.
struct SQLRow: Sendable {
    var columns: [String: SQLValue]

    subscript(_ name: String) -> SQLValue { columns[name] ?? .null }
    func string(_ name: String) -> String? { self[name].string }
    func int(_ name: String) -> Int64? { self[name].int64 }
    func uint(_ name: String) -> UInt64? { self[name].int64.map { UInt64(bitPattern: $0) } }
    func date(_ name: String) -> Date? { self[name].double.map(Date.init(timeIntervalSince1970:)) }
    func uuid(_ name: String) -> UUID? { string(name).flatMap(UUID.init(uuidString:)) }
}

/// A connection to one SQLite file through the system library (no third-party
/// package). Not thread-safe by itself: its owner (`ConversationStore`) keeps it in
/// a `Mutex` and calls it only inside that lock, so the type is `@unchecked Sendable`.
///
/// Opening sets foreign keys and secure delete (deleted rows are
/// overwritten, so a removed conversation does not linger in free pages). A file that
/// is not a database, or whose integrity check fails, is `.corrupt(path:)`; it is
/// reported, never repaired in place.
final class SQLiteConnection: @unchecked Sendable {
    let url: URL
    private var handle: OpaquePointer?
    var isOpen: Bool { handle != nil }

    /// Opens (and with `create`, creates) the file. A new file is created mode 0600
    /// before SQLite opens it; SQLite gives `-wal`/`-shm` the database file's mode.
    /// `verify` runs `PRAGMA quick_check`, which reads the whole file; without it a
    /// damaged page still fails the statement that reads it (`SQLITE_CORRUPT`).
    init(url: URL, create: Bool, verify: Bool = true) throws(ConversationStoreError) {
        self.url = url
        let fileManager = FileManager.default
        if !fileManager.fileExists(atPath: url.path) {
            guard create else { throw .notFound(url.lastPathComponent) }
            guard fileManager.createFile(atPath: url.path, contents: nil, attributes: [.posixPermissions: 0o600]) else {
                throw .io(code: SQLITE_CANTOPEN, operation: "create \(url.lastPathComponent)")
            }
        }
        try? fileManager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
        var db: OpaquePointer?
        let flags = SQLITE_OPEN_READWRITE | SQLITE_OPEN_NOMUTEX
        let code = sqlite3_open_v2(url.path, &db, flags, nil)
        handle = db
        guard code == SQLITE_OK else {
            sqlite3_close_v2(db)
            handle = nil
            throw Self.error(code, operation: "open", path: url.path)
        }
        sqlite3_extended_result_codes(db, 1)
        sqlite3_busy_timeout(db, 2_000)
        do throws(ConversationStoreError) {
            // The first statement reads the header: a file of random bytes fails here.
            // Nothing persistent is written until the owner has checked the schema
            // and calls `enableWriteAheadLog()`.
            _ = try userVersion
            try exec("PRAGMA foreign_keys = ON")
            try exec("PRAGMA secure_delete = ON")
            if verify {
                let check = try query("PRAGMA quick_check")
                guard check.count == 1, check.first?.columns.values.first?.string == "ok" else {
                    throw ConversationStoreError.corrupt(path: url.path)
                }
            }
        } catch {
            close()
            throw error
        }
    }

    deinit { close() }

    func close() {
        guard let handle else { return }
        sqlite3_close_v2(handle)
        self.handle = nil
    }

    /// Switches the file to WAL journaling (persistent; done once the schema is known).
    func enableWriteAheadLog() throws(ConversationStoreError) {
        _ = try query("PRAGMA journal_mode = WAL")
    }

    var userVersion: Int {
        get throws(ConversationStoreError) {
            Int(try query("PRAGMA user_version").first?.columns.values.first?.int64 ?? 0)
        }
    }

    func setUserVersion(_ version: Int) throws(ConversationStoreError) {
        try exec("PRAGMA user_version = \(version)")
    }

    /// Runs one or more statements without parameters.
    func exec(_ sql: String) throws(ConversationStoreError) {
        guard let handle else { throw .io(code: SQLITE_MISUSE, operation: "exec on a closed connection") }
        let code = sqlite3_exec(handle, sql, nil, nil, nil)
        guard code == SQLITE_OK else { throw Self.error(code, operation: Self.operation(sql), path: url.path) }
    }

    /// Runs one statement and discards any rows.
    func run(_ sql: String, _ values: [SQLValue] = []) throws(ConversationStoreError) {
        _ = try query(sql, values)
    }

    /// Runs one statement and returns its rows.
    func query(_ sql: String, _ values: [SQLValue] = []) throws(ConversationStoreError) -> [SQLRow] {
        guard let handle else { throw .io(code: SQLITE_MISUSE, operation: "query on a closed connection") }
        var statement: OpaquePointer?
        var code = sqlite3_prepare_v2(handle, sql, -1, &statement, nil)
        guard code == SQLITE_OK, let statement else {
            sqlite3_finalize(statement)
            throw Self.error(code, operation: Self.operation(sql), path: url.path)
        }
        defer { sqlite3_finalize(statement) }
        for (offset, value) in values.enumerated() {
            let index = Int32(offset + 1)
            switch value {
            case .null: code = sqlite3_bind_null(statement, index)
            case .integer(let number): code = sqlite3_bind_int64(statement, index, number)
            case .real(let number): code = sqlite3_bind_double(statement, index, number)
            case .text(let text): code = sqlite3_bind_text(statement, index, text, -1, Self.transient)
            case .blob(let data):
                code = data.withUnsafeBytes { bytes in
                    sqlite3_bind_blob(statement, index, bytes.baseAddress, Int32(bytes.count), Self.transient)
                }
            }
            guard code == SQLITE_OK else { throw Self.error(code, operation: "bind", path: url.path) }
        }
        var rows: [SQLRow] = []
        while true {
            code = sqlite3_step(statement)
            if code == SQLITE_DONE { break }
            guard code == SQLITE_ROW else { throw Self.error(code, operation: Self.operation(sql), path: url.path) }
            var columns: [String: SQLValue] = [:]
            for column in 0..<sqlite3_column_count(statement) {
                let name = String(cString: sqlite3_column_name(statement, column))
                switch sqlite3_column_type(statement, column) {
                case SQLITE_INTEGER: columns[name] = .integer(sqlite3_column_int64(statement, column))
                case SQLITE_FLOAT: columns[name] = .real(sqlite3_column_double(statement, column))
                case SQLITE_TEXT: columns[name] = .text(sqlite3_column_text(statement, column).map { String(cString: $0) } ?? "")
                case SQLITE_BLOB:
                    let count = Int(sqlite3_column_bytes(statement, column))
                    if let bytes = sqlite3_column_blob(statement, column), count > 0 {
                        columns[name] = .blob(Data(bytes: bytes, count: count))
                    } else {
                        columns[name] = .blob(Data())
                    }
                default: columns[name] = .null
                }
            }
            rows.append(SQLRow(columns: columns))
        }
        return rows
    }

    var lastInsertRowID: Int64 { handle.map(sqlite3_last_insert_rowid) ?? 0 }

    /// Runs `body` in one immediate transaction: committed when it returns, rolled
    /// back when it throws.
    func transaction<T>(_ body: () throws(ConversationStoreError) -> T) throws(ConversationStoreError) -> T {
        try exec("BEGIN IMMEDIATE")
        do throws(ConversationStoreError) {
            let value = try body()
            try exec("COMMIT")
            return value
        } catch {
            try? exec("ROLLBACK")
            throw error
        }
    }

    /// Moves the WAL's content into the database file and truncates the WAL, so
    /// deleted rows do not survive in it.
    func checkpoint() {
        try? exec("PRAGMA wal_checkpoint(TRUNCATE)")
    }

    // SQLITE_TRANSIENT: SQLite copies bound text and blobs before the call returns.
    private static let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)

    private static func operation(_ sql: String) -> String {
        String(sql.split(separator: " ", maxSplits: 2).prefix(2).joined(separator: " "))
    }

    /// NOTADB and CORRUPT (with extended codes) are corruption; everything else is I/O.
    static func error(_ code: Int32, operation: String, path: String) -> ConversationStoreError {
        let primary = code & 0xFF
        if primary == SQLITE_NOTADB || primary == SQLITE_CORRUPT { return .corrupt(path: path) }
        return .io(code: code, operation: operation)
    }
}
