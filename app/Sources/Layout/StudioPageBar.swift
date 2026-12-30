// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// Page coordinates remain local to the pasteboard below this strip.
@MainActor
struct StudioPageBar: View {
    @Bindable var model: LayoutWorkspaceModel
    let page: LayoutPageSummary
    let custom: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Menu {
                ForEach(model.pages) { candidate in
                    Button {
                        model.select(candidate.id)
                    } label: {
                        if candidate.id == page.id {
                            Label("\(candidate.index + 1) · \(candidate.name)", systemImage: "checkmark")
                        } else {
                            Text("\(candidate.index + 1) · \(candidate.name)")
                        }
                    }
                }
                Divider()
                LayoutAddPageMenu(model: model, custom: custom)
                Button("Duplicate Page") { model.duplicatePage(page.id) }
                Button("Move Page Up") { model.movePage(model.pageDrag(page.id), to: page.index - 1) }
                    .disabled(page.index == 0)
                Button("Move Page Down") { model.movePage(model.pageDrag(page.id), to: page.index + 1) }
                    .disabled(page.index + 1 >= model.pages.count)
            } label: {
                Label(page.name, systemImage: "doc.richtext")
                    .lineLimit(1).truncationMode(.middle)
            }
            .frame(minWidth: 92, idealWidth: 124, maxWidth: model.studioFramePath == nil ? 198 : 132, alignment: .leading)
            .disabled(!model.canSwitchSheet)
            .accessibilityLabel("Page")
            .accessibilityValue("\(page.name), \(page.index + 1) of \(model.pages.count)")
            .help("Select, add or reorder pages")
            if let path = model.studioFramePath {
                StudioFramePathView(model: model, path: path)
            } else if let scope = model.selectedArtworkScope {
                StudioSelectionBar(model: model, scope: scope)
            } else {
                ViewThatFits(in: .horizontal) {
                    Text(LayoutPageStrip.text(page, unit: model.unit)).fixedSize()
                    Text(page.dimensions(in: model.unit)).fixedSize()
                    Text(page.sizeTitle).fixedSize()
                    Color.clear.frame(width: 0)
                }
                .font(.callout).monospacedDigit().foregroundStyle(.secondary)
                .help(LayoutPageCanvas.spokenSummary(page, unit: model.unit))
            }
            Spacer(minLength: 0)
            Picker("Units", selection: $model.unit) {
                ForEach(LayoutLengthUnit.allCases) { unit in
                    Text(unit.symbol).tag(unit)
                }
            }
            .labelsHidden().fixedSize().frame(minWidth: 58)
            .disabled(!model.canSwitchSheet)
            .accessibilityLabel("Page display units")
            .help("Display units only. Paper size stays fixed.")
            Toggle(isOn: $model.guidesVisible) {
                Label("Show Page Guides", systemImage: "rectangle.dashed")
            }
            .disabled(model.guideDrag != nil)
            .toggleStyle(.button).labelStyle(.iconOnly)
            .help("Show rulers, margins, bleed and guides. Hidden guides do not snap.")
        }
        .controlSize(.small)
        .padding(.horizontal, 12).frame(height: 36)
        .background(.bar)
        .overlay(alignment: .bottom) { Divider() }
    }
}
