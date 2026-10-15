// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Explicit test scripts consume real SDK tool outputs to obtain their actual
/// run-local keys and created IDs. No fake authority, precomputed key or runner
/// exception is introduced; these scripts are not model-quality evidence.
enum GoalScript {
    struct Missing: Error { let fact: String }
    static func json(_ value: Any) throws -> String {
        String(decoding: try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]), as: UTF8.self)
    }
    struct Output { let name: String; let key: OperationKey; let text: String }
    static func outputs(_ transcript: Transcript) -> [Output] {
        transcript.compactMap { entry in
            guard case .toolOutput(let output) = entry else { return nil }
            let text = output.segments.compactMap { segment -> String? in
                if case .text(let text) = segment { return text.content }; return nil
            }.joined(separator: "\n")
            guard let line = text.split(separator: "\n").first(where: { $0.hasPrefix("operation_key: ") }),
                  let key = OperationKey(string: String(line.dropFirst("operation_key: ".count))) else { return nil }
            return Output(name: output.toolName, key: key, text: text)
        }
    }
    static func key(_ index: Int, in transcript: Transcript) throws -> String {
        let all = outputs(transcript)
        guard let run = all.last?.key.runID,
              let key = all.last(where: { $0.key.runID == run && $0.key.index == index })?.key else {
            throw Missing(fact: "Observed current-run operation key \(index)")
        }
        return key.description
    }
    static func result(_ name: String, in transcript: Transcript) throws -> JSONValue {
        let all = outputs(transcript)
        guard let run = all.last?.key.runID, let text = all.last(where: { $0.name == name && $0.key.runID == run })?.text,
              let open = text.range(of: "<untrusted origin="), let start = text[open.upperBound...].range(of: ">\n")?.upperBound,
              let end = text[start...].range(of: "\n</untrusted>")?.lowerBound else {
            throw Missing(fact: "Actual result for \(name)")
        }
        return try JSONValue.parse(String(text[start..<end]))
    }
    static func plan(_ json: String, phase: String = "document_data", reason: String) -> FakeTurn {
        FakeTurn(steps: [.toolCall(name: "switch_phase", argumentsJSON: JSONValue.object([
            "phase": .string(phase), "reason": .string(reason), "goal_plan": (try? JSONValue.parse(json)) ?? .null]).jsonText)])
    }
    static func finish(_ text: String, witnesses: [(String, Int)], answers: [String] = []) -> FakeTurn {
        FakeTurn(steps: [.toolCallWithArguments(name: "finish", arguments: { transcript in
            let evidence = try witnesses.map { id, index in
                JSONValue.object(["step_id": .string(id), "operation_key": .string(try key(index, in: transcript))])
            } + answers.map { .object(["step_id": .string($0)]) }
            return JSONValue.object(["summary": .string(text), "outcome": .string("done"),
                                     "witnesses": .array(evidence)]).jsonText
        })])
    }
    static func answerPlan() -> String {
        #"{"version":1,"steps":[{"id":"answer","description":"Provide the requested model-authored explanation","kind":"answer"}]}"#
    }

    /// Assert against the actual SDK request, rather than assuming a tool is in
    /// the host's smaller window. An inspection promise must match the next
    /// request exactly; it is still neither a map read nor permission.
    static func requireCallable(_ name: String, in request: LanguageModelExecutorGenerationRequest) throws {
        let names = request.enabledToolDefinitions.map(\.name)
        print("GOAL_SCRIPT_ACTUAL_WINDOW " + JSONValue.object([
            "intended_tool": .string(name), "enabled_tools": .array(names.map(JSONValue.string)),
        ]).jsonText)
        try #require(names.contains(name), Comment(rawValue: "Actual SDK window does not present \(name): \(names)"))
        if let inspected = outputs(request.transcript).last, inspected.name == "inspect",
           inspected.text.contains("tool: \(name)\n"), inspected.text.contains("callable_in_current_turn: false") {
            #expect(inspected.text.contains("tools: " + names.joined(separator: ", ")),
                "The actual inspection's promised window must equal the next actual SDK request")
        }
    }

    static func inspect(_ name: String,
                        capture: @escaping @Sendable (LanguageModelExecutorGenerationRequest) throws -> Void = { _ in }) -> FakeTurn {
        FakeTurn(steps: [.observeRequest { request in
            try capture(request)
            try requireCallable("inspect", in: request)
        }, .toolCall(name: "inspect", argumentsJSON: JSONValue.object(["tool_name": .string(name)]).jsonText)])
    }

    static func readNames(inspectFirst: Bool = false,
                          capture: @escaping @Sendable (LanguageModelExecutorGenerationRequest) throws -> Void) throws -> [FakeTurn] {
        let plan = #"{"version":1,"steps":[{"id":"read","description":"Read actual names","kind":"inspection","operation_id":"layer.tree.list","arguments":{}},{"id":"answer","description":"Report actual names","kind":"answer"}]}"#
        let read = [
            FakeTurn(steps: [.observeRequest { request in
                try capture(request)
                try requireCallable("layer_tree_list", in: request)
            }, .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.observeRequest(capture), .toolCall(name: "switch_phase", argumentsJSON: JSONValue.object([
                "phase": .string("document_data"), "reason": .string("layer_tree_list"), "goal_plan": try JSONValue.parse(plan)]).jsonText)]),
            FakeTurn(steps: [.observeRequest(capture), .toolCallWithArguments(name: "finish", arguments: { transcript in
                let names = try result("layer_tree_list", in: transcript).arrayValue?.compactMap { $0["name"]?.stringValue } ?? []
                return JSONValue.object(["summary": .string("Actual layers: " + names.joined(separator: ", ")), "outcome": .string("done"), "witnesses": .array([
                    .object(["step_id": .string("read"), "operation_key": .string(try key(inspectFirst ? 2 : 1, in: transcript))]),
                    .object(["step_id": .string("answer")]),
                ])]).jsonText
            })]),
        ]
        return (inspectFirst ? [inspect("layer_tree_list", capture: capture)] : []) + read
    }

    /// A deliberately scripted populated-map path for request/counter and
    /// admission mechanisms. IDs and grounding pointers come from actual output.
    static func inspectedRename(capture: @escaping @Sendable (LanguageModelExecutorGenerationRequest) throws -> Void) -> [FakeTurn] {
        let target: @Sendable (Transcript) throws -> (id: JSONValue, pointer: String) = { transcript in
            guard let rows = try result("layer_tree_list", in: transcript).arrayValue,
                  let index = rows.firstIndex(where: { $0["name"] == .string("Waterways") }), let id = rows[index]["id"] else {
                throw Missing(fact: "Inspected Waterways ID")
            }
            return (id, "/\(index)/id")
        }
        return [
            FakeTurn(steps: [.observeRequest { request in
                try capture(request); try requireCallable("layer_tree_list", in: request)
            }, .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.observeRequest(capture), .toolCallWithArguments(name: "switch_phase", arguments: { transcript in
                let actual = try target(transcript)
                let parent = String(actual.pointer.dropLast(3))
                let plan: JSONValue = .object(["version": .integer(1), "steps": .array([
                    .object(["id": .string("read"), "description": .string("Inspect actual names and IDs"), "kind": .string("inspection"),
                        "operation_id": .string("layer.tree.list"), "arguments": .object([:])]),
                    .object(["id": .string("rename"), "description": .string("Rename Waterways"), "kind": .string("effect"),
                        "operation_id": .string("layer.name.set"), "arguments": .object(["layer_id": actual.id, "name": .string("Diagnostic Rivers")]),
                        "grounding": .array([.object(["argument": .string("layer_id"), "operation_key": .string(try key(1, in: transcript)), "pointer": .string(actual.pointer)])])]),
                    .object(["id": .string("verify"), "description": .string("Verify actual final name"), "kind": .string("verification"),
                        "operation_id": .string("layer.tree.list"), "arguments": .object([:]), "verifies": .array([.string("rename")]),
                        "result_checks": .array([.object(["pointer": .string(parent + "/name"), "equals": .string("Diagnostic Rivers")])])]),
                    .object(["id": .string("answer"), "description": .string("Report verified name"), "kind": .string("answer")]),
                ])])
                return JSONValue.object(["phase": .string("document_data"), "reason": .string("layer_name_set layer_tree_list"), "goal_plan": plan]).jsonText
            })]),
            FakeTurn(steps: [.observeRequest { request in
                try capture(request); try requireCallable("layer_name_set", in: request)
            }, .toolCallWithArguments(name: "layer_name_set", arguments: { transcript in
                let actual = try target(transcript)
                return JSONValue.object(["layer_id": actual.id, "name": .string("Diagnostic Rivers")]).jsonText
            })]),
            FakeTurn(steps: [.observeRequest { request in
                try capture(request); try requireCallable("layer_tree_list", in: request)
            }, .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.observeRequest(capture), .toolCallWithArguments(name: "finish", arguments: { transcript in
                JSONValue.object(["summary": .string("Verified Diagnostic Rivers."), "outcome": .string("done"), "witnesses": .array([
                    .object(["step_id": .string("read"), "operation_key": .string(try key(1, in: transcript))]),
                    .object(["step_id": .string("rename"), "operation_key": .string(try key(3, in: transcript))]),
                    .object(["step_id": .string("verify"), "operation_key": .string(try key(4, in: transcript))]),
                    .object(["step_id": .string("answer")]),
                ])]).jsonText
            })]),
        ]
    }
}
