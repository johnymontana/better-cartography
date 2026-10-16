// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

/// #605: execute actual external DuckDB queries through Engine/ManifestTool,
/// then inspect the same decoded and fenced result that a model receives.
/// The database is exported from the native fixture, never a checked-in binary
/// or a CLI found in an environment-controlled path.
struct BoundedQueryNumericCarrierTests {
    @Test func actualEngineQueriesPreserveOrOmitNumbersAtTheSwiftBoundary() throws {
        let (engine, _, directory) = try BridgeFixtures.engineWithSquare()
        let database = directory.url.appending(path: "numeric-query.duckdb")
        try #require(try engine.exportDatabase(path: database.path))
        let databaseBefore = try Data(contentsOf: database)
        let projectBefore = try engine.projectJson()
        let revision = engine.revision()
        let canUndo = engine.canUndo()
        // The actual import creates a terminal unkeyed native job. Keep its
        // complete records, including IDs, states, results and diagnostics.
        let jobsBefore = engine.jobList()
        try #require(!jobsBefore.isEmpty, "the real import must register its terminal job")
        #expect(jobsBefore.allSatisfy { $0.state == .completed && $0.idempotencyKey == nil })
        let (catalog, _) = try BridgeFixtures.catalog(invoker: engine)
        let tool = try #require(catalog.tool(named: "data_database_query"))
        let cases: [(expression: String, expected: JSONValue?)] = [
            ("9223372036854775807::UBIGINT", .integer(Int64.max)),
            ("9223372036854775808::UBIGINT", nil),
            ("18446744073709551615::UBIGINT", nil),
            ("CAST('-0.0' AS DOUBLE)", nil),
            ("CAST('0.0' AS DOUBLE)", .integer(0)),
        ]
        for item in cases {
            for nested in [false, true] {
                let query = nested
                    ? "SELECT {'values':[{'n':\(item.expression)}]} AS nested"
                    : "SELECT \(item.expression) AS n"
                let representation = tool.invoke(argumentsJSON: JSONValue.object([
                    "database": .string(database.path), "query": .string(query),
                ]).jsonText)
                guard case .success(_, let result, let summary) = representation.outcome else {
                    Issue.record("expected actual bounded query result: \(representation.text)")
                    throw CocoaError(.coderReadCorrupt)
                }
                let rows = try #require(result["rows"]?.arrayValue)
                if let expected = item.expected {
                    #expect(result["truncated"] == .bool(false))
                    #expect(result["truncation_reason"] == .null)
                    #expect(result["returned_rows"] == .integer(1))
                    try #require(rows.count == 1)
                    let number = nested ? rows[0]["nested"]?["values"]?.arrayValue?.first?["n"] : rows[0]["n"]
                    #expect(number == expected)
                    if expected == .integer(0) {
                        #expect(number?.doubleValue?.bitPattern == Double(0).bitPattern)
                    }
                    #expect(!summary.contains("truncated"))
                } else {
                    #expect(result["truncated"] == .bool(true))
                    #expect(result["truncation_reason"] == .string("numeric_precision"))
                    #expect(result["returned_rows"] == .integer(0))
                    #expect(result["result_bytes"] == .integer(2))
                    #expect(rows.isEmpty)
                    #expect(summary.contains("truncated"))
                }
                let shown = try #require(representation.result)
                #expect(shown.value == result.jsonText)
                let lines = shown.text.split(separator: "\n", omittingEmptySubsequences: false)
                try #require(lines.count == 3)
                #expect(try JSONValue.parse(String(lines[1])) == result)
                #expect(!representation.text.contains("… truncated"))
                #expect(representation.text.utf8.count < OutcomeRepresentation.resultLimit)
                #expect(try engine.projectJson() == projectBefore)
                #expect(engine.revision() == revision)
                #expect(engine.canUndo() == canUndo)
                #expect(engine.jobList() == jobsBefore)
                #expect(try Data(contentsOf: database) == databaseBefore)
            }
        }
        let prefixes: [(query: String, expected: JSONValue)] = [
            ("SELECT i, CASE WHEN i = 0 THEN 9223372036854775807::UBIGINT WHEN i = 1 THEN 9223372036854775808::UBIGINT ELSE 0::UBIGINT END AS n FROM range(3) q(i) ORDER BY i",
             .array([.object(["i": .integer(0), "n": .integer(Int64.max)])])),
            ("SELECT i, CASE WHEN i = 0 THEN 1.5::DOUBLE WHEN i = 1 THEN CAST('-0.0' AS DOUBLE) ELSE CAST('0.0' AS DOUBLE) END AS n FROM range(3) q(i) ORDER BY i",
             .array([.object(["i": .integer(0), "n": .number(1.5)])])),
        ]
        for item in prefixes {
            let representation = tool.invoke(argumentsJSON: JSONValue.object([
                "database": .string(database.path), "query": .string(item.query),
            ]).jsonText)
            guard case .success(_, let result, let summary) = representation.outcome else {
                Issue.record("expected successful earlier-row prefix: \(representation.text)")
                throw CocoaError(.coderReadCorrupt)
            }
            #expect(result["rows"] == item.expected)
            #expect(result["returned_rows"] == .integer(1))
            #expect(result["truncated"] == .bool(true))
            #expect(result["truncation_reason"] == .string("numeric_precision"))
            #expect(summary.contains("truncated"))
            let shown = try #require(representation.result)
            #expect(shown.value == result.jsonText)
            let lines = shown.text.split(separator: "\n", omittingEmptySubsequences: false)
            try #require(lines.count == 3)
            #expect(try JSONValue.parse(String(lines[1])) == result)
            #expect(!representation.text.contains("… truncated"))
            #expect(representation.text.utf8.count < OutcomeRepresentation.resultLimit)
            #expect(try Data(contentsOf: database) == databaseBefore)
            #expect(try engine.projectJson() == projectBefore)
            #expect(engine.revision() == revision)
            #expect(engine.canUndo() == canUndo)
            #expect(engine.jobList() == jobsBefore)
        }
        let exactText = tool.invoke(argumentsJSON: JSONValue.object([
            "database": .string(database.path),
            "query": .string("SELECT CAST(18446744073709551615::UBIGINT AS VARCHAR) AS n"),
        ]).jsonText)
        guard case .success(_, let result, _) = exactText.outcome else {
            Issue.record("expected the native VARCHAR remedy: \(exactText.text)")
            throw CocoaError(.coderReadCorrupt)
        }
        #expect(result["rows"] == .array([.object(["n": .string("18446744073709551615")])]))
        #expect(result["truncated"] == .bool(false))
        #expect(try Data(contentsOf: database) == databaseBefore)
        #expect(try engine.projectJson() == projectBefore)
        #expect(engine.revision() == revision)
        #expect(engine.canUndo() == canUndo)
        #expect(engine.jobList() == jobsBefore)
    }
}
