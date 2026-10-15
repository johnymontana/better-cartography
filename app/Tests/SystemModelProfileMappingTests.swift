// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Testing

@Suite @MainActor struct SystemModelProfileMappingTests {
    @Test func theActualCatalogSystemRowReflectsEachUnavailablePrerequisite() throws {
        let catalog = try ModelCatalog.shipped()
        for status in [SystemModelStatus.available, .deviceNotEligible, .appleIntelligenceNotEnabled,
                       .modelNotReady, .unsupportedLocale] {
            let rows = ModelManagerController.profileRows(catalog: catalog, verified: Set(catalog.entries.map(\.id)), system: status)
            let row = try #require(rows.first { $0.id == ModelProfile.systemID })
            #expect(row.textEntryID == nil && row.visionEntryID == nil && row.entryIDs.isEmpty)
            #expect(row.selectable == (status == .available))
            #expect(!row.recommended && row.blockingEntryIDs.isEmpty)
            #expect(rows.first { $0.id == ModelProfile.defaultID }?.selectable == true)
        }
    }
}
