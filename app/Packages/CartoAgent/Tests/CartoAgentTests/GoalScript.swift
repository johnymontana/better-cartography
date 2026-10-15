// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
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
            "phase": .string(phase), "reason": .string(reason), "goal_plan_json": .string(json)]).jsonText)])
    }
    static func finish(_ text: String, witnesses: [(String, Int)], answers: [String] = []) -> FakeTurn {
        FakeTurn(steps: [.toolCallWithArguments(name: "finish", arguments: { transcript in
            let evidence = try witnesses.map { id, index in
                JSONValue.object(["step_id": .string(id), "operation_key": .string(try key(index, in: transcript))])
            } + answers.map { .object(["step_id": .string($0)]) }
            return JSONValue.object(["summary": .string(text), "outcome": .string("done"),
                                     "witnesses_json": .string(JSONValue.array(evidence).jsonText)]).jsonText
        })])
    }
    static func answerPlan() -> String {
        #"{"version":1,"steps":[{"id":"answer","description":"Provide the requested model-authored explanation","kind":"answer"}]}"#
    }
}
