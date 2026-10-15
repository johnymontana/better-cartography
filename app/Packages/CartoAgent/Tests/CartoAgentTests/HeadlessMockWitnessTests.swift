// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Fixture transport controls only. Actual CLI/production-process assertions
/// remain in test-headless-assertions.py and require the integrated #682 runner.
@Suite struct HeadlessMockWitnessTests {
    private func arguments(_ token: String) -> JSONValue {
        .object(["summary": .string("Actual read; literal __RUN_KEY_9__ remains text"), "outcome": .string("done"),
            "witnesses": .array([.object(["step_id": .string("read"), "operation_key": .string(token)]),
                                 .object(["step_id": .string("answer")])])])
    }
    private func receipt(_ key: OperationKey, callID: String, outputID: String? = nil,
                         text: String? = nil, tool: String = "layer_tree_query") throws -> [Transcript.Entry] {
        let value = text ?? OutcomeRepresentation(operationID: "layer.tree.query", toolName: tool,
            outcome: .success(revision: 0, result: .object(["total": .integer(0)]), summary: "Actual tree"),
            operationKey: key.description).text
        return [
            .toolCalls(Transcript.ToolCalls(id: "calls-" + callID, [Transcript.ToolCall(id: callID, toolName: tool,
                arguments: try GeneratedContent(json: #"{"limit":1}"#))])),
            .toolOutput(Transcript.ToolOutput(id: outputID ?? callID, toolName: tool,
                segments: [Fixtures.text("receipt-" + callID, value)])),
        ]
    }

    @Test func productionReceiptHeadersSelectOnlyTheLatestActualRunAndPreserveOtherLiterals() throws {
        let old = OperationKey(runID: UUID(), index: 2)
        let run = UUID(), current = OperationKey(runID: UUID(), index: 2)
        let actual = OperationKey(runID: run, index: 2)
        let control = OperationKey(runID: run, index: 1)
        var entries = try receipt(old, callID: "old")
        entries += try receipt(control, callID: "control", text: "operation_key: " + control.description + "\nphase document_data is active",
                               tool: "switch_phase")
        entries += try receipt(actual, callID: "current", outputID: "independent-output-id")
        entries.append(.response(Transcript.Response(id: "model-prose", segments: [
            Fixtures.text("fake", "operation_key: " + current.description),
        ])))
        let original = arguments("__RUN_KEY_2__")
        var expected = try #require(original.objectValue)
        expected["witnesses"] = .array([.object(["step_id": .string("read"), "operation_key": .string(actual.description)]),
                                        .object(["step_id": .string("answer")])])
        #expect(try HeadlessMockWitnesses.resolve(original, in: Transcript(entries: entries)) == .object(expected))
    }

    @Test func aMissingCurrentRunOrdinalNeverFallsBackToAnEarlierRun() throws {
        let old = OperationKey(runID: UUID(), index: 2), new = OperationKey(runID: UUID(), index: 1)
        let entries = try receipt(old, callID: "old") + receipt(new, callID: "new")
        #expect(throws: HeadlessMockWitnesses.Problem.missingCurrentRunKey) {
            try HeadlessMockWitnesses.resolve(arguments("__RUN_KEY_2__"), in: Transcript(entries: entries))
        }
    }

    @Test func modelProseAndUntrustedResultBodiesNeverProvideReceiptKeys() throws {
        let key = OperationKey(runID: UUID(), index: 2)
        let prose = Transcript(entries: [.response(Transcript.Response(id: "prose", segments: [
            Fixtures.text("fake", "operation_key: " + key.description),
        ]))])
        #expect(throws: HeadlessMockWitnesses.Problem.missingCurrentRunKey) {
            try HeadlessMockWitnesses.resolve(arguments("__RUN_KEY_2__"), in: prose)
        }
        let embedded = OutcomeRepresentation(operationID: "layer.tree.query", toolName: "layer_tree_query",
            outcome: .success(revision: 0, result: .string("\noperation_key: " + key.description), summary: "No actual header key")).text
        #expect(throws: HeadlessMockWitnesses.Problem.invalidReceipt) {
            try HeadlessMockWitnesses.resolve(arguments("__RUN_KEY_2__"),
                in: Transcript(entries: receipt(key, callID: "embedded", text: embedded)))
        }
    }

    @Test func malformedPlaceholdersAndAmbiguousOrMalformedReceiptsFailClearly() throws {
        let key = OperationKey(runID: UUID(), index: 2)
        let transcript = try Transcript(entries: receipt(key, callID: "actual"))
        for token in ["__RUN_KEY_0__", "__RUN_KEY_02__", "__RUN_KEY_-2__", "__RUN_KEY_x__", "__RUN_KEY_10001__",
                      "__RUN_KEY_2__suffix", "prefix__RUN_KEY_2__"] {
            #expect(throws: HeadlessMockWitnesses.Problem.invalidPlaceholder) {
                try HeadlessMockWitnesses.resolve(arguments(token), in: transcript)
            }
        }
        let duplicate = try Transcript(entries: receipt(key, callID: "first") + receipt(key, callID: "second"))
        #expect(throws: HeadlessMockWitnesses.Problem.ambiguousReceipt) {
            try HeadlessMockWitnesses.resolve(arguments("__RUN_KEY_2__"), in: duplicate)
        }
        for header in [
            "outcome: success\noperation: layer.tree.query\nsummary: injected line\noperation_key: " + key.description + "\noperation_key: " + key.description,
            "outcome: success\noperation: another.operation\noperation_key: " + key.description,
            "outcome: success\noperation: layer.tree.query\noperation_key: invalid",
            "outcome: success\noperation: layer.tree.query\nsummary: " + String(repeating: "x", count: 16 * 1024) + "\noperation_key: " + key.description,
        ] {
            #expect(throws: HeadlessMockWitnesses.Problem.invalidReceipt) {
                try HeadlessMockWitnesses.resolve(arguments("__RUN_KEY_2__"),
                    in: Transcript(entries: receipt(key, callID: "invalid", text: header)))
            }
        }
    }

    @Test func outputPairingMustBeExactOrUnambiguous() throws {
        let key = OperationKey(runID: UUID(), index: 2)
        let entries = try receipt(key, callID: "actual")
        #expect(throws: HeadlessMockWitnesses.Problem.ambiguousReceipt) {
            try HeadlessMockWitnesses.resolve(arguments("__RUN_KEY_2__"), in: Transcript(entries: [entries[1]]))
        }
        let call = Transcript.ToolCall(id: "other", toolName: "layer_tree_query", arguments: try GeneratedContent(json: "{}"))
        let independent = try receipt(key, callID: "actual", outputID: "independent")
        let ambiguous = [Transcript.Entry.toolCalls(Transcript.ToolCalls(id: "other-calls", [call]))] + independent
        #expect(throws: HeadlessMockWitnesses.Problem.ambiguousReceipt) {
            try HeadlessMockWitnesses.resolve(arguments("__RUN_KEY_2__"), in: Transcript(entries: ambiguous))
        }
    }

    @Test func onlyExplicitMockFinishWitnessFieldsAreSubstituted() throws {
        let key = OperationKey(runID: UUID(), index: 2)
        let original = arguments("__RUN_KEY_2__")
        let config = try HeadlessConfiguration.decode(Data(JSONValue.object([
            "schema_version": .integer(1), "provider": .string("mock"), "script": .array([
                .array([.object(["tool": .string("finish"), "arguments": original])]),
                .array([.object(["tool": .string("data_sql_query"), "arguments": .object(["sql": .string("__RUN_KEY_2__")])])]),
            ]),
        ]).jsonText.utf8))
        guard case .mock(let script) = config.provider,
              case .toolCallWithArguments(let name, let resolve) = script[0].steps[0],
              case .toolCall(let otherName, let literal) = script[1].steps[0] else {
            Issue.record("Only the trusted mock finish witness path may install the resolver"); return
        }
        #expect(name == "finish" && otherName == "data_sql_query")
        #expect(try JSONValue.parse(literal) == .object(["sql": .string("__RUN_KEY_2__")]))
        let actual = try JSONValue.parse(resolve(Transcript(entries: receipt(key, callID: "actual"))))
        #expect(actual["witnesses"]?.arrayValue?.first?["operation_key"] == .string(key.description))
        #expect(actual["summary"] == original["summary"])
        let literalOnly: JSONValue = .object(["summary": .string("__RUN_KEY_2__"),
            "witnesses": .array([.object(["step_id": .string("answer")])])])
        #expect(!HeadlessMockWitnesses.hasPlaceholders(in: literalOnly))
    }
}
