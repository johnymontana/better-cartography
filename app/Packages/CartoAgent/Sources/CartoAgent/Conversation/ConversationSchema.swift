// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The conversation store's SQLite schema (#324), version 1, kept in `PRAGMA
/// user_version`. A file written by a newer schema is `.incompatibleSchema` and is
/// never opened for writing; a damaged one is `.corrupt`. Neither is repaired in place
/// and neither blocks the document: the caller shows "history unavailable".
enum ConversationSchema {
    static let version = 1

    /// Every table and index. Times are seconds since 1970 (REAL); ids are lowercase
    /// UUID strings; JSON columns hold snake_case JSON.
    static let statements = """
    CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
    CREATE TABLE IF NOT EXISTS sessions (id TEXT PRIMARY KEY, opened_at REAL, package_path_redacted TEXT,
        app_build TEXT, revision INTEGER, opened_seq INTEGER, saved_revision INTEGER, saved_seq INTEGER,
        saved_at REAL);
    CREATE TABLE IF NOT EXISTS conversations (id TEXT PRIMARY KEY, title TEXT, created_at REAL, updated_at REAL,
        goal TEXT);
    CREATE TABLE IF NOT EXISTS runs (id TEXT PRIMARY KEY,
        conversation_id TEXT REFERENCES conversations(id) ON DELETE CASCADE, state TEXT, started_at REAL,
        ended_at REAL, model_json TEXT, goal TEXT, base_revision INTEGER, final_revision INTEGER,
        transcript_json TEXT);
    CREATE TABLE IF NOT EXISTS events (seq INTEGER PRIMARY KEY AUTOINCREMENT, conversation_id TEXT, run_id TEXT,
        at REAL, kind TEXT, operation_key TEXT, capability_id TEXT, revision INTEGER, text TEXT,
        payload_json TEXT, model_json TEXT, attachment_id TEXT);
    CREATE TABLE IF NOT EXISTS effects (operation_key TEXT PRIMARY KEY, run_id TEXT, capability_id TEXT,
        status TEXT, job_id TEXT, revision_before INTEGER, revision_after INTEGER, change_label TEXT,
        flags_json TEXT, updated_at REAL, session_id TEXT);
    CREATE TABLE IF NOT EXISTS approvals (id TEXT PRIMARY KEY, run_id TEXT, operation_key TEXT,
        capability_id TEXT, effect TEXT, binding_sha256 TEXT, state TEXT, created_at REAL, resolved_at REAL,
        expiry_reason TEXT);
    CREATE TABLE IF NOT EXISTS constraints (id TEXT PRIMARY KEY, conversation_id TEXT, text TEXT,
        active INTEGER, source_event_seq INTEGER, retired_by_event_seq INTEGER);
    CREATE TABLE IF NOT EXISTS engine_constraint_facts (document_id TEXT NOT NULL, constraint_id TEXT NOT NULL, conversation_id TEXT,
        record_json TEXT NOT NULL, active INTEGER, removed INTEGER, operation_key TEXT,
        event_seq INTEGER, recorded_at REAL, PRIMARY KEY(document_id, constraint_id));
    CREATE TABLE IF NOT EXISTS questions (id TEXT PRIMARY KEY, conversation_id TEXT, text TEXT, state TEXT,
        source_event_seq INTEGER, answer_event_seq INTEGER);
    CREATE TABLE IF NOT EXISTS attachments (id TEXT PRIMARY KEY, event_seq INTEGER, kind TEXT, mime TEXT,
        bytes INTEGER, blob BLOB, evicted INTEGER, revision INTEGER);
    CREATE INDEX IF NOT EXISTS events_conversation ON events(conversation_id, seq);
    CREATE INDEX IF NOT EXISTS events_run ON events(run_id);
    CREATE INDEX IF NOT EXISTS events_operation ON events(operation_key);
    CREATE INDEX IF NOT EXISTS effects_run ON effects(run_id);
    CREATE INDEX IF NOT EXISTS approvals_state ON approvals(state);
    """

    /// The tables a version-1 file holds, for `check`.
    static let tables: Set<String> = [
        "meta", "sessions", "conversations", "runs", "events", "effects", "approvals", "constraints",
        "questions", "attachments",
    ]

    /// Creates the schema in an empty file and records its identity in `meta`.
    static func create(on db: SQLiteConnection, documentID: String, parentDocumentID: String?,
                       appBuild: String, now: Date = Date()) throws(ConversationStoreError) {
        try db.transaction { () throws(ConversationStoreError) in
            try db.exec(statements)
            let rows: [(String, String?)] = [
                ("schema_version", String(version)),
                ("document_id", documentID),
                ("parent_document_id", parentDocumentID),
                ("created_at", ISO8601DateFormatter().string(from: now)),
                ("app_build", appBuild),
            ]
            for (key, value) in rows {
                try db.run("INSERT OR IGNORE INTO meta (key, value) VALUES (?, ?)", [.text(key), .optional(value)])
            }
            try db.setUserVersion(version)
        }
    }

    /// Columns added to version 1 before it was released (#324 review round 3: the
    /// session that committed an effect, and each session's last recorded save).
    /// A file an earlier development build wrote gets them on open.
    static let addedColumns: [(table: String, column: String, type: String)] = [
        ("sessions", "opened_seq", "INTEGER"), ("sessions", "saved_revision", "INTEGER"),
        ("sessions", "saved_seq", "INTEGER"), ("sessions", "saved_at", "REAL"), ("effects", "session_id", "TEXT"),
    ]

    /// Adds any of `addedColumns` a version-1 file lacks.
    static func addMissingColumns(on db: SQLiteConnection) throws(ConversationStoreError) {
        // Additive local facts, separate from legacy text constraints: engine
        // identifiers are opaque strings and must not be coerced to UUIDs.
        try db.exec("""
            CREATE TABLE IF NOT EXISTS engine_constraint_facts (document_id TEXT NOT NULL, constraint_id TEXT NOT NULL, conversation_id TEXT,
                record_json TEXT NOT NULL, active INTEGER, removed INTEGER, operation_key TEXT,
                event_seq INTEGER, recorded_at REAL, PRIMARY KEY(document_id, constraint_id))
            """)
        for (table, column, type) in addedColumns {
            let present = try db.query("SELECT name FROM pragma_table_info(?)", [.text(table)])
                .contains { $0.string("name") == column }
            if !present { try db.exec("ALTER TABLE \(table) ADD COLUMN \(column) \(type)") }
        }
    }

    /// Fails for a newer schema, a file without the version-1 tables, or a file
    /// another document's id is recorded in.
    static func check(on db: SQLiteConnection, documentID: String) throws(ConversationStoreError) {
        let found = try db.userVersion
        guard found <= version else { throw .incompatibleSchema(found: found, expected: version) }
        let present = Set(try db.query("SELECT name FROM sqlite_master WHERE type = 'table'").compactMap { $0.string("name") })
        guard tables.isSubset(of: present) else { throw .corrupt(path: db.url.path) }
        let recorded = try db.query("SELECT value FROM meta WHERE key = 'document_id'").first?.string("value")
        guard recorded == documentID else { throw .corrupt(path: db.url.path) }
    }

    /// The `meta` value of `key`.
    static func meta(_ key: String, on db: SQLiteConnection) -> String? {
        (try? db.query("SELECT value FROM meta WHERE key = ?", [.text(key)]))?.first?.string("value")
    }
}
