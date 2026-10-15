// Better Cartography — proprietary, see app/LICENSE.
import Testing
@testable import CartoAgent

@Suite struct HeadlessTurnTests {
    @Test func injectedAuthorityAndMalformedScriptTurnsAreRefused() throws {
        for source in [
            #"{"turn":"prompt","text":"change opacity","approval_id":"injected"}"#,
            #"{"turn":"prompt","text":"  "}"#,
            #"{"turn":"manual","operation_id":"layer.visibility.set","arguments":{},"origin":"agent"}"#,
            #"{"turn":"approval","scope":"export.raster.run","answer":"auto"}"#,
            #"{"turn":"approval","scope":"export.raster.run","answer":"approve","arguments_subset":[]}"#,
            #"{"turn":"host_context","context":{},"shell":"ignored"}"#,
        ] {
            let value = try JSONValue.parse(source)
            #expect(throws: HeadlessProtocolError.invalidTurn) { try HeadlessTurn.decode(value) }
        }
    }

    @Test func anApprovalMustMatchTheActualPendingOperationAndValues() throws {
        let subset = try JSONValue.parse(#"{"layer":"actual","value":0.5}"#)
        let actual = try JSONValue.parse(#"{"layer":"actual","value":0.5,"extra":true}"#)
        #expect(HeadlessTurn.matches(scope: "layer.opacity.set", argumentsSubset: subset,
                                     operationID: "layer.opacity.set", arguments: actual))
        #expect(!HeadlessTurn.matches(scope: "layer.opacity.set", argumentsSubset: subset,
                                      operationID: "layer.visibility.set", arguments: actual))
        #expect(!HeadlessTurn.matches(scope: "layer.opacity.set", argumentsSubset: subset,
                                      operationID: "layer.opacity.set", arguments: try JSONValue.parse(#"{"layer":"replacement","value":0.5}"#)))
        #expect(HeadlessTurn.matches(scope: "layer.opacity.set", argumentsSubset: .null,
                                     operationID: "layer.opacity.set", arguments: actual))
    }

    @Test func taskBudgetCannotBeResetOrOverflowedByConfigurationFields() throws {
        let value = try JSONValue.parse(#"{"wall_seconds":120,"tool_calls":20,"repairs":2}"#)
        let budget = try HeadlessBudgets.decode(value)
        #expect(budget.wallSeconds == 120 && budget.toolCalls == 20 && budget.repairs == 2)
        #expect(try HeadlessBudgets.decode(JSONValue.parse(#"{"wall_seconds":1,"tool_calls":1,"repairs":null}"#)).repairs == nil)
        for source in [
            #"{"wall_seconds":0,"tool_calls":1}"#,
            #"{"wall_seconds":1,"tool_calls":-1}"#,
            #"{"wall_seconds":1,"tool_calls":4294967296}"#,
            #"{"wall_seconds":1,"tool_calls":1,"repairs":-1}"#,
            #"{"wall_seconds":1,"tool_calls":1,"reset":true}"#,
        ] {
            #expect(throws: HeadlessProtocolError.invalidStart) { try HeadlessBudgets.decode(JSONValue.parse(source)) }
        }
    }

    @Test func registryApprovalMatchesTheEngineScopeWithoutRewritingReplay() throws {
        let key = OperationKey(runID: .init(), index: 1)
        let arguments = try JSONValue.parse(#"{"id":"layer.opacity.set","arguments":{"layer":"actual","value":0.5},"expected_revision":9}"#)
        let pending = AgentToolCompletion(key: key, operationID: "capability.registry.run", arguments: arguments,
            expectedRevision: 9, outcome: .needsApproval(approvalID: "actual-grant", effect: "project_mutation", scope: "layer.opacity.set"))
        let subset = try JSONValue.parse(#"{"layer":"actual","value":0.5}"#)
        #expect(HeadlessTurn.matches(scope: "layer.opacity.set", argumentsSubset: subset, pending: pending))
        #expect(!HeadlessTurn.matches(scope: "capability.registry.run", argumentsSubset: .null, pending: pending))
        #expect(!HeadlessTurn.matches(scope: "layer.opacity.set", argumentsSubset: try JSONValue.parse(#"{"layer":"other"}"#), pending: pending))
        #expect(pending.operationID == "capability.registry.run" && pending.arguments == arguments && pending.key == key)
        let wrongScope = AgentToolCompletion(key: key, operationID: pending.operationID, arguments: arguments,
            expectedRevision: 9, outcome: .needsApproval(approvalID: "different", effect: "project_mutation", scope: "layer.visibility.set"))
        #expect(!HeadlessTurn.matches(scope: "layer.opacity.set", argumentsSubset: .null, pending: wrongScope))
        let recursive = AgentToolCompletion(key: key, operationID: pending.operationID,
            arguments: try JSONValue.parse(#"{"id":"capability.registry.run","arguments":{"id":"layer.opacity.set","arguments":{}}}"#),
            expectedRevision: 9, outcome: pending.outcome)
        #expect(!HeadlessTurn.matches(scope: "layer.opacity.set", argumentsSubset: .null, pending: recursive))
    }
}
