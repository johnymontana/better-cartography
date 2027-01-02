// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The inspector while the Layout workspace is shown (board 18, callout 8;
/// the Layout tab only: Preflight and Proof come with #380/#382): the
/// selected page's size, orientation, margins and bleed, and the unit they
/// are shown in. Each accepted control is one engine undo step
/// (`page.setup.set`); nothing is computed or stored here.
@MainActor
struct LayoutPageInspector: View {
    @Bindable var model: LayoutWorkspaceModel
    /// Edit each margin on its own; otherwise one value sets all four.
    @State private var separateMargins = false
    @State private var profile: RouteProfileModel?
    @State private var showingSwatches = false

    var body: some View {
        Form {
            if model.showSymbolLibrary {
                LayoutSymbolLibrary(model: model)
            } else if let page = model.selectedPage {
                Button("Swatches & Color Settings…", systemImage: "swatchpalette") { showingSwatches = true }
                    .disabled(model.textDraft != nil || model.typographyDraftPending || model.penDraft != nil)
                    .sheet(isPresented: $showingSwatches) { LayoutSwatches(layout: model) }
                Button("Route Profile…", systemImage: "chart.xyaxis.line") {
                    profile = RouteProfileModel(layout: model, pageID: page.id)
                }
                .disabled(model.textDraft != nil || model.typographyDraftPending || model.penDraft != nil)
                .sheet(item: $profile) { RouteProfileSheet(model: $0) }
                if model.selectedText != nil || model.typographyDraftPending {
                    if let target = model.typographyTarget(), let library = model.typeLibrary(),
                       library.revision == target.record.revision {
                        LayoutTypographyInspector(model: model, target: target, library: library)
                    } else {
                        Section("Typography") {
                            if model.textDraft?.composing == true {
                                Text("Finish input composition to format this range.").foregroundStyle(.secondary)
                            } else if model.typographyDraftPending {
                                Button("Commit Text and Format Selection") { model.commitForTypography() }
                            } else { Text("Reselect the current text to format it.").foregroundStyle(.secondary) }
                        }
                    }
                }
                if model.selectedText == nil && !model.typographyDraftPending {
                    if let scope = model.pathScope {
                        StudioPathInspector(model: model, scope: scope)
                    }
                    if let item = model.selection.items.first, model.selection.items.count == 1,
                       let shape = item.shape, let origin = model.gestureOrigin() {
                        LayoutShapeInspector(model: model, item: item, shape: shape, origin: origin).id("shape-\(item.id)")
                    }
                    if let item = model.selectedLegend { LayoutLegendInspector(model: model, legend: item).id(item.id) }
                    if let item = model.selectedFurniture {
                        StudioFurnitureInspector(model: model, item: item).id(item.id)
                    }
                    if let item = model.selectedTerrainItem, let info = model.terrainInfo(item.id) {
                        LayoutTerrainFrameInspector(model: model, item: item, frame: info).id(item.id)
                    }
                    if model.selection.items.count == 1, let item = model.selection.items.first,
                       item.kind == .path || item.kind.isShape {
                        ArtworkAppearanceInspector(model: model, item: item).id(item.id)
                        if item.graphicStyle == nil {
                            LayoutStrokeInspector(model: model, item: item).id(item.id)
                        }
                    }
                    // #874: one selected image shows its box, crop and resolution.
                    if let item = model.selectedImageItem, let image = model.imageRecord(item.id) {
                        LayoutImageInspector(model: model, image: image)
                    }
                    pageSection(page)
                    marginsSection(page)
                    Section {
                        LayoutLengthField(title: "Bleed", points: page.bleedPt, unit: model.unit,
                                          commit: { model.apply(.bleed($0), to: page.id, actionName: "Change Bleed") },
                                          session: model.session, invalid: { invalid($0, "Bleed") })
                    } footer: {
                        Text("How far artwork may extend past the trim on every side.")
                    }
                    Section {
                        Picker("Units", selection: $model.unit) {
                            ForEach(LayoutLengthUnit.allCases) { Text($0.title).tag($0) }
                        }
                        LabeledContent("Stored as", value: "physical points")
                    }
                    // #847: one selected map frame shows its box and contents.
                    if let item = model.selectedFrameItem, let frame = model.frameRecord(item.id) {
                        LayoutFrameInspector(model: model, frame: frame)
                    }
                    if model.selectedFrameItem == nil, model.selectedImageItem == nil, model.selectedLegend == nil,
                       model.selectedFurniture == nil, model.selectedTerrainItem == nil {
                        Section {
                            Text(model.selection.isEmpty
                                 ? "Select a map frame on the page or in Items on This Page to set its centre and scale."
                                 : "Move and resize the selection on the page; a map frame's centre and scale are set here when it is selected alone.")
                                .font(.callout).foregroundStyle(.secondary)
                        }
                    }
                }
                if let message = model.errorMessage {
                    Section {
                        Label(message, systemImage: "exclamationmark.triangle")
                            .foregroundStyle(.red)
                            .accessibilityLabel("Refused: \(message)")
                    }
                }
            } else if let message = model.pageListError {
                Section {
                    Label(message, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.red)
                        .accessibilityLabel("Pages unavailable: \(message)")
                }
            } else {
                Section {
                    Text("Add a page to set its size, margins and bleed.")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }
        }
        .formStyle(.grouped)
        .sheet(isPresented: $model.showTypeLibrary) { LayoutTextStylesLibrary(model: model) }
        // Another page gets new fields: a draft typed for one page is never
        // handed to the next one's patch. Focus leaving a field (Return,
        // Tab, a click in the page list) commits it first; a field torn
        // down still holding its draft (Remove Page, Undo) abandons it.
        .id(model.selectedPage?.id)
        .onChange(of: model.selectedPage?.id, initial: true) { _, _ in
            separateMargins = model.selectedPage.map { $0.uniformMargin == nil } ?? false
        }
    }

    @ViewBuilder private func pageSection(_ page: LayoutPageSummary) -> some View {
        Section("Page · \(page.name)") {
            Picker("Size", selection: Binding<LayoutPagePreset?>(get: { page.preset }, set: { preset in
                guard let preset else { return }
                model.apply(.size(preset, keeping: page), to: page.id, actionName: "Change Page Size")
            })) {
                ForEach(LayoutPagePreset.allCases) { Text($0.name).tag(Optional($0)) }
                if page.preset == nil { Text("Custom").tag(LayoutPagePreset?.none) }
            }
            Picker("Orientation", selection: Binding(get: { page.orientation }, set: { orientation in
                guard let patch = LayoutPagePatch.orientation(orientation, of: page) else { return }
                model.apply(patch, to: page.id, actionName: "Change Orientation")
            })) {
                ForEach(LayoutPageOrientation.allCases) { Text($0.rawValue).tag($0) }
            }
            LayoutLengthField(title: "Width", points: page.width, unit: model.unit,
                              commit: { model.apply(.width($0, of: page), to: page.id, actionName: "Change Page Width") },
                              session: model.session, invalid: { invalid($0, "Width") })
            LayoutLengthField(title: "Height", points: page.height, unit: model.unit,
                              commit: { model.apply(.height($0, of: page), to: page.id, actionName: "Change Page Height") },
                              session: model.session, invalid: { invalid($0, "Height") })
        }
    }

    @ViewBuilder private func marginsSection(_ page: LayoutPageSummary) -> some View {
        Section("Margins") {
            Toggle("Separate margins", isOn: $separateMargins)
            if separateMargins {
                ForEach(LayoutMarginSide.allCases) { side in
                    LayoutLengthField(title: "\(side.title) margin", points: page.margin(side), unit: model.unit,
                                      commit: { model.apply(.margin(side, $0, of: page), to: page.id,
                                                            actionName: "Change \(side.title) Margin") },
                                      session: model.session, invalid: { invalid($0, "\(side.title) margin") })
                }
            } else {
                LayoutLengthField(title: "Margins", points: page.uniformMargin ?? page.margin(.top), unit: model.unit,
                                  commit: { model.apply(.margins(all: $0), to: page.id, actionName: "Change Margins") },
                                  session: model.session, invalid: { invalid($0, "Margins") })
            }
        }
    }

    private func invalid(_ text: String, _ title: String) { _ = model.length(text, title: title) }
}
