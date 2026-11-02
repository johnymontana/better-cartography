// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct TableRangeControls: View {
    @Binding var draft: IntakeOutputDraft
    let preview: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if draft.isDelimited {
                Toggle("Choose delimiter, encoding and header", isOn: $draft.rangeSettings.customDelimited)
            }
            if draft.rangeSettings.isExplicit {
                if draft.rangeSettings.worksheet {
                    TextField("Worksheet range, such as B2:E40 (blank for occupied cells)", text: $draft.rangeSettings.range)
                } else {
                    Picker("Delimiter", selection: $draft.rangeSettings.delimiter) {
                        Text("Comma").tag("comma"); Text("Tab").tag("tab"); Text("Semicolon").tag("semicolon"); Text("Vertical bar").tag("pipe")
                    }
                    Picker("Source encoding", selection: $draft.rangeSettings.encoding) {
                        Text("UTF-8").tag("utf8"); Text("ISO-8859-1 (Latin-1)").tag("latin1")
                    }
                }
                TextField("Header row (blank for generated column names)", text: $draft.rangeSettings.header)
                Button("Preview Stored Values", action: preview)
                if let data = draft.rangePreview, draft.reviewedSettings == draft.rangeSettings {
                    Text("\(data.table.featureCount ?? 0) records · \(data.skippedEmptyRows) empty rows skipped")
                    ForEach(data.table.fields.indices, id: \.self) { i in
                        if data.columns.indices.contains(i) {
                            let column = data.columns[i]
                            let field = data.table.fields[i]
                            Text("\(field.name) · \(field.dataType) · \(column.empty) empty · \(column.dates) dates · \(column.cachedFormulas) cached formula values")
                            if let row = column.firstUnsavedRow {
                                Text("\(column.missingFormulaValues) missing formula results and \(column.errors) spreadsheet errors. First affected row: \(row). Omit this field or correct the source.").foregroundStyle(.orange)
                            }
                        }
                    }
                    DisclosureGroup("Sample records") {
                        ForEach(data.sample, id: \.sourceRow) { row in
                            Text(verbatim: "Row \(row.sourceRow)   " + row.values.map { $0 ?? "∅" }.joined(separator: "  |  ")).textSelection(.enabled)
                        }
                    }
                }
            }
        }
        .onChange(of: draft.rangeSettings) { _, _ in draft.resetRange() }
    }
}
