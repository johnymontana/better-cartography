import SwiftUI

struct ContentView: View {
    @Bindable var model: ConceptModel
    @FocusState private var composerFocused: Bool

    var body: some View {
        HStack(spacing: 0) {
            if model.layout.sidebarDocked {
                SidebarView(model: model).frame(width: 250)
                    .background(.regularMaterial)
                Divider()
            }
            ZStack {
                switch model.workspace {
                case .map: workspace.transition(.opacity)
                case .catalog: CatalogView(model: model).transition(.opacity)
                case .processing: ProcessingView(model: model).transition(.opacity)
                case .layout: LayoutView(model: model).transition(.opacity)
                }
                fetchAndToast
                exportOverlay
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            if model.layout.inspectorDocked {
                Divider()
                inspector.frame(width: 310).background(.regularMaterial)
            }
        }
        .overlay(alignment: .leading) {
            if model.panelOverlay == .sidebar && !model.layout.sidebarDocked {
                panel("Layers", panel: .sidebar) { SidebarView(model: model) }
                    .frame(width: 250).shadow(radius: 12, x: 4)
            }
        }
        .overlay(alignment: .trailing) {
            if model.panelOverlay == .inspector && !model.layout.inspectorDocked {
                panel("Inspector", panel: .inspector) { inspector }
                    .frame(width: 310).shadow(radius: 12, x: -4)
            }
        }
        .toolbar { toolbar }
        .navigationTitle(model.workspace == .map ? "Larkspur Range" : model.workspace == .catalog ? "Catalog" : model.workspace == .processing ? "Geoprocessing" : "Layout")
        .navigationSubtitle(subtitle)
        .sheet(isPresented: Binding(get: { model.connectFor != nil }, set: { if !$0 { model.connectFor = nil } })) {
            ConnectSheet(model: model)
        }
        .sheet(isPresented: Binding(get: { model.refreshSource != nil }, set: { if !$0 { model.refreshSource = nil } })) {
            RefreshSheet(model: model)
        }
        .sheet(isPresented: $model.showExport) {
            ExportSheet(model: model)
        }
        .sheet(isPresented: $model.showFreeze) {
            FreezeSheet(model: model)
        }
        .onChange(of: model.composerFocusRequest) { composerFocused = true }
        .onExitCommand {
            if !model.dismissTransient() { composerFocused = false }
        }
        // The native bridge owns the 800×500 OUTER-frame minimum. Do not impose a
        // 500-point content minimum as well: the toolbar needs part of that height.
        .frame(minWidth: 800, maxWidth: .infinity, minHeight: 380, maxHeight: .infinity)
    }

    private func panel<Content: View>(_ title: String, panel: ConceptPanel,
                                     @ViewBuilder content: () -> Content) -> some View {
        VStack(spacing: 0) {
            HStack {
                Text(title).font(.headline)
                Spacer()
                Button { model.panelOverlay = nil } label: { Image(systemName: "xmark") }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Close \(title) overlay")
            }.padding(12)
            Divider()
            content()
        }
        .frame(maxHeight: .infinity)
        .background(.regularMaterial)
        .overlay(Rectangle().stroke(.separator.opacity(0.5)))
    }

    private var inspector: some View {
        VStack(spacing: 0) {
            if let draft = model.pendingInspectorEdit {
                VStack(alignment: .leading, spacing: 8) {
                    Label("Inspector kept open", systemImage: "pencil.line")
                        .font(.headline)
                    Text("Simulated pending edit · resizing and Escape preserve this text.")
                        .font(.caption).foregroundStyle(.secondary)
                    TextField("Uncommitted inspector text", text: Binding(
                        get: { model.pendingInspectorEdit ?? draft },
                        set: { model.pendingInspectorEdit = $0 }))
                        .textFieldStyle(.roundedBorder)
                    HStack {
                        Button("Discard Draft") { model.finishInspectorEdit(discard: true) }
                        Spacer()
                        Button("Commit Draft") { model.finishInspectorEdit(discard: false) }
                    }.controlSize(.small)
                }.padding(12)
                Divider()
            } else {
                Button("Simulate pending inspector edit") { model.beginInspectorEdit() }
                    .controlSize(.small).padding(10)
                Divider()
            }
            InspectorView(model: model)
        }
    }

    private var subtitle: String {
        if model.workspace == .catalog { return "Find and add data to Larkspur Range" }
        if model.workspace == .processing { return "Analyse Larkspur Range on this Mac" }
        if model.workspace == .layout {
            let p = model.layoutState.page
            let proof = model.proof.on ? " · Proofing \(model.proof.profile)" : ""
            return "\(p.name) · \(Int(p.sizeMM.width))×\(Int(p.sizeMM.height)) mm\(proof)"
        }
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
        GeometryReader { geo in
            ZStack {
                Color(nsColor: .underPageBackgroundColor).ignoresSafeArea()
                MapCanvasView(model: model).ignoresSafeArea(edges: .top)
                VStack {
                    HStack(alignment: .top) {
                        workspaceBadges
                        Spacer(minLength: 4)
                        if !model.layout.compactAssistant {
                            AssistantCard(model: model, maximumWidth: min(330, geo.size.width - 32))
                        }
                    }.padding(16)
                    Spacer(minLength: 4)
                    VStack(alignment: .trailing, spacing: 10) {
                        if model.layout.compactAssistant && !model.cardHidden && model.phase.hasCard {
                            ScrollView {
                                AssistantCard(model: model, maximumWidth: min(330, geo.size.width - 32))
                            }
                            .scrollBounceBehavior(.basedOnSize)
                            .frame(width: min(330, geo.size.width - 32))
                            .frame(maxHeight: max(140, geo.size.height - 150))
                        }
                        ComposerView(model: model, focused: $composerFocused)
                    }
                    .frame(maxWidth: min(600, geo.size.width - 32))
                    .padding(16)
                }
            }
            .overlay(alignment: .bottomTrailing) {
                zoomPill.padding(16).padding(.bottom, 68)
            }
        }
    }

    private var workspaceBadges: some View {
        VStack(alignment: .leading, spacing: 8) {
            if model.isPreviewing {
                Label("Previewing — not applied", systemImage: "eye")
                    .font(.callout.weight(.medium))
                    .padding(.horizontal, 12).padding(.vertical, 7)
                    .glassEffect(.regular.tint(.accentColor.opacity(0.25)), in: .capsule)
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

    private var exportOverlay: some View {
        VStack {
            Spacer()
            HStack {
                Spacer()
                ExportCard(model: model)
            }
            .padding(.trailing, 16)
            .padding(.bottom, 78)
        }
        .animation(.snappy, value: model.export?.stage)
        .allowsHitTesting(model.export != nil)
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
            Button { model.toggleSidebar() } label: { Label("Layers", systemImage: "sidebar.leading") }
                .help("Show or hide Layers (⌥⌘S)")
        }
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
                Button("PDF for Print…") { model.showExport = true }
                Button("PNG…") { model.showExport = true }
                Button("GeoPackage…") {}
            } label: {
                Label("Export", systemImage: "square.and.arrow.up")
            }
        }
        ToolbarItem(placement: .primaryAction) {
            Button {
                model.toggleInspector()
            } label: {
                Label("Inspector", systemImage: "sidebar.trailing")
            }
        }
    }
}
