// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Foundation
import Testing

@MainActor
struct ThematicGuideTests {
    @Test func ratioNeedsADistinctDenominatorAndUnscaledUnits() throws {
        let fields = [
            ThematicCatalog.Field(name: "vacant", sql: #""vacant""#, dataType: "BIGINT"),
            ThematicCatalog.Field(name: "total", sql: #""total""#, dataType: "INTEGER"),
            ThematicCatalog.Field(name: "id", sql: #""id""#, dataType: "VARCHAR")
        ]
        var spec = ThematicRecipe()
        spec.valueSql = fields[0].sql
        spec.units = "ratio"
        for denied in [nil, fields[0].sql, fields[2].sql] {
            spec.denominatorSql = denied
            #expect(throws: (any Error).self) {
                try ThematicInspectorModel.validate(spec, measure: .rate, fields: fields)
            }
        }
        spec.denominatorSql = fields[1].sql
        try ThematicInspectorModel.validate(spec, measure: .rate, fields: fields)
        for measure in [ThematicGoal.Measure.total, .density, .undecided] {
            #expect(throws: (any Error).self) {
                try ThematicInspectorModel.validate(spec, measure: measure, fields: fields)
            }
        }
        spec.units = "%"
        #expect(throws: (any Error).self) {
            try ThematicInspectorModel.validate(spec, measure: .rate, fields: fields)
        }
        spec.denominatorSql = nil
        spec.units = "units per km²"
        spec.perSquareKm = true
        try ThematicInspectorModel.validate(spec, measure: .density, fields: fields)
    }
}
