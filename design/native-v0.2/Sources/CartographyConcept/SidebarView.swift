import SwiftUI

struct SidebarView: View {
    @Bindable var model: ConceptModel

    var body: some View {
        VStack(spacing: 0) {
            Group {
                switch model.workspace {
                case .map: layers
                case .catalog: catalog
                case .processing: processing
                case .layout: LayoutSidebar(model: model)
                }
            }
            .listStyle(.sidebar)
            footer
        }
        .safeAreaInset(edge: .top) {
            Picker("", selection: Binding(get: { model.workspace }, set: { w in withAnimation(.snappy) { model.workspace = w } })) {
                Label("Layers", systemImage: "square.3.layers.3d").tag(Workspace.map)
                Label("Catalog", systemImage: "books.vertical").tag(Workspace.catalog)
                Label("Geoprocessing", systemImage: "gearshape.2").tag(Workspace.processing)
                Label("Layout", systemImage: "doc.richtext").tag(Workspace.layout)
            }
            .controlSize(.small)
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(.horizontal, 12)
            .padding(.bottom, 6)
        }
    }

    private var layers: some View {
        List(selection: $model.selection) {
            Section("Page") { ForEach(LayerID.page) { row($0) } }
            Section("Layers") { ForEach(model.layerList) { row($0) } }
            Section("Sources") { ForEach(model.sourceList) { row($0) } }
        }
    }

    private var catalog: some View {
        List(selection: $model.collection) {
            Section {
                Label(CatalogCollection.suggested.title, systemImage: CatalogCollection.suggested.symbol)
                    .tag(CatalogCollection.suggested)
            }
            Section("Overture Maps") {
                ForEach(CatalogCollection.overture) { c in
                    Label(c.title, systemImage: c.symbol).tag(c)
                }
            }
            Section("Open Data") {
                ForEach(CatalogCollection.openData) { c in
                    Label(c.title, systemImage: c.symbol).tag(c)
                }
            }
            Section("On This Mac") {
                Label(CatalogCollection.local.title, systemImage: CatalogCollection.local.symbol)
                    .tag(CatalogCollection.local)
            }
        }
        .onChange(of: model.collection) {
            if model.collection != .suggested,
               let first = Catalog.all.first(where: { $0.collection == model.collection }) {
                model.selectedDataset = first.id
            }
        }
    }

    private var processing: some View {
        List(selection: Binding(get: { model.recipe }, set: { if let r = $0 { model.choose(r) } })) {
            Section("Terrain") {
                ForEach(Recipe.terrainGroup) { recipeRow($0) }
            }
            Section("Analysis") {
                ForEach(Recipe.analysisGroup) { recipeRow($0) }
            }
            Section("Not in This Concept") {
                ForEach([("Watershed", "drop.triangle"), ("Point Density", "circle.hexagongrid"), ("Cost Distance", "point.bottomleft.forward.to.arrow.triangle.scurvepath")], id: \.0) { item in
                    Label(item.0, systemImage: item.1).foregroundStyle(.tertiary).selectionDisabled()
                }
            }
            Section("Recent Runs") {
                ForEach(model.runs.prefix(5)) { run in
                    Label {
                        VStack(alignment: .leading, spacing: 1) {
                            Text(run.recipe.title)
                            Text("\(run.outcome) · \(run.date.formatted(date: .omitted, time: .shortened))")
                                .font(.caption2).foregroundStyle(.secondary)
                        }
                    } icon: {
                        Image(systemName: run.outcome.hasPrefix("Stopped") ? "stop.circle" : "clock.arrow.circlepath")
                    }
                    .selectionDisabled()
                }
            }
        }
    }

    private func recipeRow(_ r: Recipe) -> some View {
        Label {
            VStack(alignment: .leading, spacing: 1) {
                Text(r.title)
                Text(r.subtitle).font(.caption2).foregroundStyle(.secondary)
            }
        } icon: {
            Image(systemName: r.symbol).foregroundStyle(r.tint)
        }
        .tag(r)
    }

    private var footer: some View {
        HStack(spacing: 8) {
            Image(systemName: model.workspace == .catalog ? "network" : model.workspace == .layout ? "ruler" : "cpu")
                .foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 1) {
                Text(model.workspace == .catalog ? "Catalog" : model.workspace == .processing ? "Local processing" : model.workspace == .layout ? "Layout" : "On-device assistant")
                    .font(.caption.weight(.medium))
                Text(model.workspace == .catalog ? "Descriptors cached · Oct 14" : model.workspace == .processing ? "8 cores · no network" : model.workspace == .layout ? "Physical points · mm/in/pt explicit" : "Ready · runs locally")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Circle().fill(.green).frame(width: 7, height: 7)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }

    private func row(_ id: LayerID) -> some View {
        let hidden = model.hidden.contains(id)
        let locked = model.locked.contains(id)
        let touched = model.isPreviewing && (model.proposal?.touches.contains(id) ?? false)
        return HStack(spacing: 6) {
            Label {
                VStack(alignment: .leading, spacing: 1) {
                    Text(id.name)
                    Text(id.kind)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            } icon: {
                Image(systemName: id.symbol)
            }
            .opacity(hidden ? 0.45 : 1)
            Spacer(minLength: 4)
            if id.isImported {
                Image(systemName: "arrow.down.circle")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .help("Imported from the catalog")
            }
            if touched {
                Image(systemName: "sparkles")
                    .foregroundStyle(.tint)
                    .help("Changed by the pending proposal")
                    .transition(.scale.combined(with: .opacity))
            }
            if locked {
                Image(systemName: "lock.fill")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .help(id.isSource ? "Read-only source data" : "Protected — the assistant asks before changing this")
            }
            if !id.isSource {
                Button {
                    model.toggleVisibility(id)
                } label: {
                    Image(systemName: hidden ? "eye.slash" : "eye")
                        .foregroundStyle(hidden ? .secondary : .tertiary)
                }
                .buttonStyle(.borderless)
                .help(hidden ? "Show" : "Hide")
            }
        }
        .tag(id)
        .contextMenu {
            if !id.isSource {
                Button(hidden ? "Show" : "Hide") { model.toggleVisibility(id) }
                Button(locked ? "Allow Assistant Changes" : "Protect from Assistant") { model.toggleLock(id) }
                Divider()
                Button("Ask Assistant About \(id.name)…") {
                    model.selection = id
                    model.focusComposer()
                }
            }
            if id == .trail {
                Button("Edit Anchors") { model.selection = .trail; model.tool = .direct }
                Button("Freeze to Artwork…") { model.showFreeze = true }
            }
        }
    }
}
