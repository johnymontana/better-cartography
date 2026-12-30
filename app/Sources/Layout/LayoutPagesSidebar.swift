// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The Layout workspace's sidebar (board 18, callout 1): the pages in page
/// order, each with its size and item count, Add Page with the paper
/// presets, rename and remove. Every change is one undo step in the engine.
@MainActor
struct LayoutPagesSidebar: View {
    @Bindable var model: LayoutWorkspaceModel
    @State private var addingCustom = false
    @State private var removing: LayoutPageDependencies?

    var body: some View {
        VStack(spacing: 0) {
            ScrollViewReader { proxy in
                List(selection: Binding(get: { model.selectedPage?.id }, set: { model.select($0) })) {
                    Section("Pages") {
                        ForEach(model.pages) { page in
                            row(page).tag(page.id).id(page.id)
                                .draggable(model.pageDrag(page.id))
                                .dropDestination(for: LayoutPageDrag.self) { items, _ in
                                    guard items.count == 1, let source = items.first else { return false }
                                    return model.movePage(source, to: page.index)
                                }
                        }
                    }
                    // #847: the selected page's items; a row selects its item.
                    if model.selectedPage != nil { LayoutItemsSection(model: model) }
                }
                .listStyle(.sidebar)
                .accessibilityLabel("Pages")
                // Double-click renames; the menu renames or removes.
                .contextMenu(forSelectionType: String.self) { ids in
                    if let id = ids.first, model.pages.contains(where: { $0.id == id }) {
                        Button("Rename…") { model.select(id); model.renamingPageID = id }
                        Button("Duplicate Page") { model.duplicatePage(id) }
                        if let index = model.pages.firstIndex(where: { $0.id == id }) {
                            Button("Move Page Up") { model.movePage(model.pageDrag(id), to: index - 1) }
                                .disabled(index == 0)
                            Button("Move Page Down") { model.movePage(model.pageDrag(id), to: index + 1) }
                                .disabled(index + 1 == model.pages.count)
                        }
                        Button("Remove Page…") { removing = model.pageDependencies(id) }
                    }
                } primaryAction: { ids in
                    if let id = ids.first, model.pages.contains(where: { $0.id == id }) { model.select(id); model.renamingPageID = id }
                }
                .onChange(of: model.preflightReveal) { _, reveal in
                    if let reveal { proxy.scrollTo(reveal.id, anchor: .center) }
                }
            }
            Divider()
            HStack(spacing: 8) {
                LayoutAddPageMenu(model: model, custom: { addingCustom = true })
                    .fixedSize()
                Button {
                    if let id = model.selectedPage?.id { removing = model.pageDependencies(id) }
                } label: { Label("Remove Page", systemImage: "minus") }
                    .labelStyle(.iconOnly)
                    .disabled(model.selectedPage == nil)
                    .help("Remove the selected page and its artwork")
                    .accessibilityLabel("Remove Page")
                Spacer()
                // #847: Layout ▸ Add Map Frame.
                Button { model.addMapFrame() } label: { Label("Map Frame", systemImage: "map") }
                    .disabled(model.selectedPage == nil)
                    .help("Add a map frame of the current map view to the page's margin box")
                    .accessibilityLabel("Add Map Frame")
                // #874: File ▸ Place….
                Button { PlaceImage.choose(into: model) } label: { Label("Image", systemImage: "photo") }
                    .labelStyle(.iconOnly)
                    .disabled(model.selectedPage == nil)
                    .help("Place a PNG, JPEG or TIFF image on the page (⇧⌘P)")
                    .accessibilityLabel("Place Image")
            }
            .padding(.horizontal, 12).padding(.vertical, 8)
            LayoutFooter()
        }
        .sheet(item: $removing) { report in LayoutRemovePageSheet(model: model, report: report) }
        .sheet(isPresented: $addingCustom) { LayoutCustomPageSheet(model: model) }
    }

    @ViewBuilder private func row(_ page: LayoutPageSummary) -> some View {
        Label {
            VStack(alignment: .leading, spacing: 1) {
                if model.renamingPageID == page.id {
                    LayoutCommitField(text: page.name, accessibilityName: "Page name", commit: { name in
                        model.apply(.rename(name), to: page.id, actionName: "Rename Page")
                    }, onEnd: { model.renamingPageID = nil }, focusOnAppear: true, session: model.session)
                } else {
                    Text(page.name)
                }
                Text(page.listCaption).font(.caption2).foregroundStyle(.secondary)
            }
        } icon: {
            Image(systemName: "doc.richtext").accessibilityHidden(true)
        }
        .accessibilityElement(children: model.renamingPageID == page.id ? .contain : .combine)
        .accessibilityAction(named: "Rename") { model.renamingPageID = page.id }
        .accessibilityAction(named: "Duplicate Page") { model.duplicatePage(page.id) }
        .accessibilityAction(named: "Remove Page") { removing = model.pageDependencies(page.id) }
    }
}

/// Add Page: the presets, portrait or landscape, and a custom size.
@MainActor
struct LayoutAddPageMenu: View {
    let model: LayoutWorkspaceModel
    let custom: () -> Void

    var body: some View {
        Menu {
            ForEach(LayoutPagePreset.allCases) { preset in
                Menu("\(preset.name) — \(preset.caption)") {
                    Button("Portrait") { model.addPage(preset, landscape: false) }
                    Button("Landscape") { model.addPage(preset, landscape: true) }
                }
            }
            Divider()
            Button("Custom Size…", action: custom)
        } label: {
            Label("Add Page", systemImage: "plus")
        }
        .help("Add a page of a paper size")
        .accessibilityLabel("Add Page")
    }
}

/// The sidebar's footer, as board 18 shows it: lengths are stored as points.
@MainActor
struct LayoutFooter: View {
    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "ruler").foregroundStyle(.secondary).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text("Layout").font(.caption.weight(.medium))
                Text("Physical points · mm/in/pt explicit").font(.caption2).foregroundStyle(.secondary)
            }
            Spacer()
        }
        .padding(.horizontal, 14).padding(.vertical, 10)
        .accessibilityElement(children: .combine)
    }
}

/// Add Page › Custom Size…: a width and height in the workspace's unit.
@MainActor
struct LayoutCustomPageSheet: View {
    let model: LayoutWorkspaceModel
    @Environment(\.dismiss) private var dismiss
    @State private var width = ""
    @State private var height = ""
    @State private var error: String?

    var body: some View {
        Form {
            Section("Custom Page Size") {
                TextField("Width (\(model.unit.symbol))", text: $width)
                    .accessibilityLabel("Width in \(model.unit.spokenName)")
                TextField("Height (\(model.unit.symbol))", text: $height)
                    .accessibilityLabel("Height in \(model.unit.spokenName)")
                if let error {
                    Text(error).font(.callout).foregroundStyle(.red)
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 340)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            ToolbarItem(placement: .confirmationAction) { Button("Add Page", action: add) }
        }
        .onAppear {
            let a4 = LayoutPagePreset.a4.sizePt(landscape: false)
            width = model.unit.format(a4[0]); height = model.unit.format(a4[1])
        }
    }

    private func add() {
        guard let w = model.unit.parse(width), let h = model.unit.parse(height) else {
            error = "Type the width and height as numbers of \(model.unit.spokenName)."
            return
        }
        if model.addPage(LayoutPageSpec(sizePt: [w, h])) != nil { dismiss() } else { error = model.errorMessage }
    }
}
