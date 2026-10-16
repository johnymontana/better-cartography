import SwiftUI

struct ContentView: View {
    @Bindable var model: ConceptModel
    @FocusState private var composerFocused: Bool

    var body: some View {
        NavigationSplitView {
            SidebarView(model: model)
                .navigationSplitViewColumnWidth(min: 220, ideal: 250, max: 320)
        } detail: {
            ZStack {
                switch model.workspace {
                case .map: workspace.transition(.opacity)
                case .catalog: CatalogView(model: model).transition(.opacity)
                case .processing: ProcessingView(model: model).transition(.opacity)
                }
                fetchAndToast
            }
            .frame(minWidth: 560, idealWidth: 760, maxWidth: .infinity)
            .toolbar { toolbar }
        }
        .inspector(isPresented: $model.showInspector) {
            InspectorView(model: model)
                .inspectorColumnWidth(min: 270, ideal: 310, max: 400)
        }
        .navigationTitle(model.workspace == .map ? "Larkspur Range" : model.workspace == .catalog ? "Catalog" : "Geoprocessing")
        .navigationSubtitle(subtitle)
        .sheet(isPresented: Binding(get: { model.connectFor != nil }, set: { if !$0 { model.connectFor = nil } })) {
            ConnectSheet(model: model)
        }
        .sheet(isPresented: Binding(get: { model.refreshSource != nil }, set: { if !$0 { model.refreshSource = nil } })) {
            RefreshSheet(model: model)
        }
        .onChange(of: model.composerFocusRequest) { composerFocused = true }
        .frame(minWidth: 1040, minHeight: 680)
    }

    private var subtitle: String {
        if model.workspace == .catalog { return "Find and add data to Larkspur Range" }
        if model.workspace == .processing { return "Analyse Larkspur Range on this Mac" }
        if model.isPreviewing { return "Previewing proposal — not applied" }
        let sel: String
        switch model.selection {
        case .trail?: sel = String(format: "High Route · %.2f km", model.state.route.lengthMetres / 1000)
        case let s?: sel = s.name
        case nil: sel = "No selection"
        }
        return "\(sel) · 1:25 000 · UTM 32N"
    }

    private var workspace: some View {
        ZStack {
            Color(nsColor: .underPageBackgroundColor).ignoresSafeArea()

            MapCanvasView(model: model)
                .ignoresSafeArea(edges: .top)

            VStack {
                HStack(alignment: .top) {
                    VStack(alignment: .leading, spacing: 8) {
                        if model.isPreviewing {
                            Label("Previewing — not applied", systemImage: "eye")
                                .font(.callout.weight(.medium))
                                .padding(.horizontal, 12).padding(.vertical, 7)
                                .glassEffect(.regular.tint(.accentColor.opacity(0.25)), in: .capsule)
                                .transition(.move(edge: .top).combined(with: .opacity))
                        }
                        if model.isEditingNodes {
                            VectorBar(model: model)
                            AnchorReadout(model: model)
                        } else if model.tool == .direct || model.tool == .pen {
                            Label("Select the High Route to edit its anchors", systemImage: "cursorarrow.and.square.on.square.dashed")
                                .font(.callout)
                                .padding(.horizontal, 12).padding(.vertical, 7)
                                .glassEffect(.regular, in: .capsule)
                        }
                    }
                    .transition(.move(edge: .top).combined(with: .opacity))
                    Spacer()
                    AssistantCard(model: model)
                        .transition(.asymmetric(insertion: .scale(scale: 0.92, anchor: .topTrailing).combined(with: .opacity),
                                                removal: .opacity))
                }
                .padding(16)
                .animation(.snappy, value: model.isEditingNodes)
                Spacer()
                ZStack(alignment: .bottom) {
                    HStack(alignment: .bottom) {
                        Spacer()
                        zoomPill
                    }
                    ComposerView(model: model, focused: $composerFocused)
                        .padding(.horizontal, 130)
                }
                .padding(16)
            }
        }
    }

    private var fetchAndToast: some View {
        VStack {
            Spacer()
            HStack(alignment: .bottom) {
                Spacer()
                VStack(alignment: .trailing, spacing: 10) {
                    FetchCard(model: model)
                }
            }
            .padding(.trailing, 16)
            .padding(.bottom, model.workspace == .map ? 78 : 72)
        }
        .overlay(alignment: .bottom) {
            if let toast = model.toast {
                Text(toast)
                    .font(.callout.weight(.medium))
                    .padding(.horizontal, 14).padding(.vertical, 8)
                    .glassEffect(.regular, in: .capsule)
                    .padding(.bottom, model.workspace == .map ? 78 : 76)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .animation(.snappy, value: model.fetch?.stage)
        .allowsHitTesting(model.fetch != nil)
    }

    private var zoomPill: some View {
        HStack(spacing: 2) {
            Button { model.zoom = max(0.5, model.zoom - 0.15) } label: { Image(systemName: "minus") }
            Button { model.zoom = 1; model.pan = .zero } label: {
                Text(model.zoom == 1 && model.pan == .zero ? "Fit" : "\(Int(model.zoom * 100))%")
                    .monospacedDigit().frame(minWidth: 36)
            }
            Button { model.zoom = min(3, model.zoom + 0.15) } label: { Image(systemName: "plus") }
        }
        .buttonStyle(.borderless)
        .font(.caption)
        .padding(.horizontal, 10).padding(.vertical, 6)
        .glassEffect(.regular.interactive(), in: .capsule)
        .animation(.snappy, value: model.zoom)
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .navigation) {
            Picker("Tool", selection: $model.tool) {
                ForEach(Tool.allCases) { t in
                    Image(systemName: t.symbol).help(t.name).tag(t)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .disabled(model.workspace != .map)
        }
        ToolbarItem(placement: .primaryAction) {
            ActivityPill(model: model)
        }
        ToolbarItem(placement: .primaryAction) {
            Button {
                withAnimation(.snappy) { model.workspace = model.workspace == .map ? .catalog : .map }
            } label: {
                Label(model.workspace == .map ? "Add Data" : "Back to Map",
                      systemImage: model.workspace == .map ? "plus.rectangle.on.folder" : "map")
            }
            .help(model.workspace == .map ? "Find and add data from the catalog (⇧⌘D)" : "Return to the map")
        }
        ToolbarItem(placement: .primaryAction) {
            Menu {
                Button("PDF for Print…") {}
                Button("PNG…") {}
                Button("GeoPackage…") {}
            } label: {
                Label("Export", systemImage: "square.and.arrow.up")
            }
        }
        ToolbarItem(placement: .primaryAction) {
            Button {
                model.showInspector.toggle()
            } label: {
                Label("Inspector", systemImage: "sidebar.trailing")
            }
        }
    }
}
