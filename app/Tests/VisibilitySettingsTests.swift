// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor @Suite(.serialized)
struct VisibilitySettingsTests {
    @Test func nativeApplyPreservesUnknownHeightAndUsesDocumentUndo() throws {
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        func inspect() throws -> VisibilitySettingsDraft {
            try VisibilitySettingsDraft(inspectionJSON: document.engine.visibilitySettings())
        }
        var preset = try inspect()
        #expect(!preset.saved)
        #expect(preset.observerHeight.isEmpty)
        #expect(preset.settings.regions.count == 5)
        #expect(preset.regionEstimates.count == 5 && preset.regionEstimates.allSatisfy { $0 == nil })
        preset.maxDistance = "20000"
        var error: Error?
        manager.beginUndoGrouping()
        let changed = document.applyVisibilitySettings(preset, incarnation: incarnation) { error = $0 }
        manager.endUndoGrouping()
        #expect(error == nil)
        #expect(changed)
        let saved = try inspect()
        #expect(saved.saved)
        #expect(saved.settings.observerHeightM == nil)
        #expect(saved.settings.maxDistanceM == 20_000)
        #expect(saved.settings.analysisId == preset.settings.analysisId)

        // Reject a stale draft without replacing the accepted settings.
        preset.maxDistance = "50000"
        #expect(!document.applyVisibilitySettings(preset, incarnation: incarnation) { error = $0 })
        #expect(error != nil)
        #expect(try inspect().settings.maxDistanceM == 20_000)
        manager.undo()
        #expect(try !inspect().saved)
        manager.redo()
        #expect(try inspect().settings.maxDistanceM == 20_000)
    }

    @Test func largeResourcePayloadRetainsUnsignedBytes() throws {
        let data = Data("""
            {
                "width": 2, "height": 3, "observer_window": [2,3],
                "working_payload_bytes": 42, "staging_payload_bytes": 18446744073709551615,
                "exceeds_working_limit": false, "exceeds_staging_limit": true
            }
            """.utf8)
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let grid = try decoder.decode(VisibilitySettingsDraft.RegionEstimate.Grid.self, from: data)
        #expect(grid.exceedsStagingLimit)
        #expect(grid.stagingPayloadBytes == UInt64.max)
        #expect(VisibilitySettingsDraft.byteCount(grid.stagingPayloadBytes) == "\(UInt64.max.formatted()) bytes")
    }

    @Test func badEntryAndReplacedDocumentDoNotInstallPreset() throws {
        let document = MapDocument()
        defer { document.close() }
        var draft = try VisibilitySettingsDraft(inspectionJSON: document.engine.visibilitySettings())
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        var message: String?
        draft.observerHeight = "NaN"
        #expect(!document.applyVisibilitySettings(draft, incarnation: incarnation) { message = tableErrorMessage($0) })
        #expect(message?.contains("finite") == true)
        draft.observerHeight = "0"
        #expect(!document.applyVisibilitySettings(draft, incarnation: "another document") { message = tableErrorMessage($0) })
        #expect(message?.contains("replaced") == true)
        let original = try VisibilitySettingsDraft(inspectionJSON: document.engine.visibilitySettings())
        #expect(!original.saved)
        #expect(original.observerHeight.isEmpty)
    }
}
