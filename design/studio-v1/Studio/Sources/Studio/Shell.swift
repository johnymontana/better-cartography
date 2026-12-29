import SwiftUI

@main struct StudioPrototype: App {
  @State private var model = Studio()
  var body: some Scene {
    Window("Tetons", id: "studio") {
      StudioRoot(s: model)
    }
    .windowResizability(.contentMinSize)
    .defaultSize(width: 1392, height: 825)
    .windowToolbarStyle(.unified)
    .commands {
      CommandGroup(replacing: .newItem) {
        Button("Reset Tetons Sample…") { model.showReset = true }
        Button("Export Page Image…") { exportPage(model) }.keyboardShortcut("e")
      }
      CommandGroup(replacing: .undoRedo) {
        Button("Undo " + (model.history.last?.name ?? "")) { model.reverse() }.disabled(
          model.history.isEmpty
        ).keyboardShortcut("z")
        Button("Redo " + (model.undone.last?.name ?? "")) { model.reverse(true) }.disabled(
          model.undone.isEmpty
        ).keyboardShortcut("z", modifiers: [.command, .shift])
      }
      CommandMenu("Studio") {
        Button("Workbench") { model.jump(.workbench) }.keyboardShortcut("1")
        Button("Drawing Board") { model.jump(.drawing) }.keyboardShortcut("2")
        Button("Proof Room") { model.jump(.proof) }.keyboardShortcut("3")
        Divider()
        Button("Show or Hide Layers") {
          model.jump(.workbench)
          model.showLayers.toggle()
        }.keyboardShortcut("l", modifiers: [.command, .option])
        Button("Show or Hide Inspector") {
          model.jump(.workbench)
          model.showInspector.toggle()
        }.keyboardShortcut("i", modifiers: [.command, .option])
        Button("River Table") {
          model.jump(.workbench)
          model.showTable.toggle()
        }.keyboardShortcut("t", modifiers: [.command, .option])
        Divider()
        Button("Zoom In") { model.zoom(1.25) }.keyboardShortcut("=")
        Button("Zoom Out") { model.zoom(0.8) }.keyboardShortcut("-")
        Button("Reset View") { model.home() }.keyboardShortcut("0")
        Divider()
        Button("Ask or Resume Preview") { model.askHere() }.keyboardShortcut("k").disabled(
          model.running)
        Button("Stop Request") { model.stop() }.keyboardShortcut(".").disabled(!model.running)
        Button("Apply Preview") { model.apply() }.keyboardShortcut(.return, modifiers: .command)
          .disabled(!model.activeReview || model.stale || model.compare?.before == true)
      }
      CommandGroup(replacing: .help) {
        Button("Explore the Prototype") { model.showGuide = true }.keyboardShortcut(
          "?", modifiers: .command)
      }
    }
  }
}
struct StudioRoot: View {
  @Bindable var s: Studio
  @State private var layerPopover = false
  var body: some View {
    VStack(spacing: 0) {
      ZStack {
        switch s.room {
        case .workbench: Workbench(s: s)
        case .drawing: DrawingBoard(s: s)
        case .proof: ProofRoom(s: s)
        }
        if let subject = s.ask, subject.room == s.room {
          VStack {
            Spacer()
            Composer(s: s, item: subject).id(subject.name)
          }.padding(24)
        } else if s.activeReview, let p = s.compare {
          VStack {
            Spacer()
            Review(s: s, proposal: p)
          }.padding(.bottom, 18)
        }
      }.frame(maxWidth: .infinity, maxHeight: .infinity)
      Divider()
      Footer(s: s)
    }
    .frame(minWidth: 800, minHeight: 500)
    .background(Color(nsColor: .windowBackgroundColor))
    .preferredColorScheme(s.room == .drawing ? .dark : nil)
    .toolbar {
      ToolbarItem(placement: .navigation) {
        if s.room == .workbench {
          Button("Layers", systemImage: "sidebar.left") { s.showLayers.toggle() }.help(
            "Toggle layers · ⌥⌘L")
        } else {
          Button("Layers", systemImage: "square.3.layers.3d") { layerPopover.toggle() }
            .popover(isPresented: $layerPopover, arrowEdge: .top) {
              LayerList(s: s, simple: true).frame(width: 246, height: 545)
            }
        }
      }
      ToolbarItem(placement: .principal) {
        Picker("Workspace", selection: Binding(get: { s.room }, set: { s.jump($0) })) {
          ForEach(Room.allCases) { r in Text(r.rawValue).tag(r) }
        }.pickerStyle(.segmented).labelsHidden().fixedSize().help("Switch workspace · ⌘1, ⌘2, ⌘3")
      }
      ToolbarItemGroup(placement: .primaryAction) {
        if s.running {
          Button("Stop", systemImage: "stop.fill") { s.stop() }.help("Stop · ⌘.")
        } else if s.compare != nil && !s.activeReview {
          Button("Resume", systemImage: "play.fill") { s.askHere() }.help(
            "Resume the parked preview")
        } else {
          Button("Ask", systemImage: "sparkles") {
            if s.ask != nil && s.ask?.room == s.room { s.ask = nil } else { s.askHere() }
          }.disabled(s.activeReview).help("Ask about the current edit · ⌘K · Scripted")
        }
        if s.room == .workbench {
          Button("Inspector", systemImage: "sidebar.right") { s.showInspector.toggle() }.help(
            "Toggle inspector · ⌥⌘I")
        } else if s.room == .proof {
          Button("Export Page Image", systemImage: "square.and.arrow.up") { exportPage(s) }.help(
            "Export the committed page as a PNG · ⌘E")
        } else {
          Button("Fit Map", systemImage: "arrow.down.right.and.arrow.up.left") { s.home() }.help(
            "Reset view · ⌘0")
        }
      }
      ToolbarItem(placement: .automatic) {
        Menu("Options", systemImage: "ellipsis.circle") {
          Button("Explore the prototype…") { s.showGuide = true }
          Button("Edit document brief") {
            s.jump(.workbench)
            s.showInspector = true
            s.tab = .brief
          }
          Button("Export page image…") { exportPage(s) }
          Divider()
          Button("Reset Tetons sample…") { s.showReset = true }
        }
      }
    }
    .onExitCommand { s.escape() }
    .sheet(isPresented: $s.showGuide) { Guide(s: s) }
    .confirmationDialog(
      "Start over with the original Tetons map?", isPresented: $s.showReset,
      titleVisibility: .visible
    ) {
      Button("Reset sample", role: .destructive) { s.reset() }
      Button("Cancel", role: .cancel) {}
    } message: {
      Text("This clears the changes, history and suggestions in this prototype session.")
    }
  }
}
struct Footer: View {
  @Bindable var s: Studio
  var body: some View {
    HStack(spacing: 12) {
      if s.room == .workbench {
        Button {
          s.showTable.toggle()
        } label: {
          Label("Table", systemImage: "tablecells")
        }.foregroundStyle(s.showTable ? Color.accentColor : .primary)
          .help("Show or hide Rivers · ⌥⌘T")
        Divider().frame(height: 14)
      }
      Button {
        s.reverse()
      } label: {
        Image(systemName: "arrow.uturn.backward")
      }.disabled(s.history.isEmpty).help("Undo · ⌘Z")
      Button {
        s.reverse(true)
      } label: {
        Image(systemName: "arrow.uturn.forward")
      }.disabled(s.undone.isEmpty).help("Redo · ⇧⌘Z")
      Divider().frame(height: 14)
      if let text = s.toast {
        Text(text).foregroundStyle(.primary).lineLimit(1).help(text)
      } else if s.running {
        ProgressView().controlSize(.small)
        Text("Preparing example…")
      } else if s.compare != nil {
        Text(
          s.activeReview
            ? (s.stale ? "Map changed · Preview out of date" : "Preview · Not applied")
            : "Preview parked")
      } else if s.room == .workbench {
        Text("Map  ›  \(s.layer.rawValue)").lineLimit(1)
      } else if s.room == .drawing {
        Text(
          s.tool == .label
            ? "Drag a name to move it. Drag the round handle to rotate."
            : s.tool == .route
              ? "Click to extend the study route."
              : s.tool == .light
                ? "Drag the sun to change the light." : "Drag to pan. Pinch to zoom."
        ).lineLimit(1)
      } else {
        Text(
          "Page 1  ·  5 × 7 in  ·  \(s.printing ? "Simulated print review" : s.applied ? "Current page" : "Linked comparison")"
        )
      }
      Spacer()
      ViewThatFits {
        HStack(spacing: 14) {
          if s.room != .proof {
            let p = s.room == .workbench ? s.work : s.board
            Text(
              String(
                format: "%.2f° N   %.2f° W", 43.95 - p.center.y / 2760, 111 - p.center.x / 2000)
            ).monospacedDigit()
          }
          Label("Prototype · In memory", systemImage: "square.stack.3d.up")
        }.fixedSize()
        Text("Prototype")
      }
      Button {
        s.showGuide = true
      } label: {
        Image(systemName: "questionmark.circle").font(.system(size: 14))
      }.help("Explore this prototype")
    }.font(.system(size: 11.5)).buttonStyle(.plain).foregroundStyle(.secondary)
      .padding(.horizontal, 16).frame(height: 31)
  }
}
struct Guide: View {
  @Bindable var s: Studio
  var body: some View {
    VStack(alignment: .leading, spacing: 18) {
      HStack {
        Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 60, height: 60)
        VStack(alignment: .leading, spacing: 3) {
          Text("A studio for the Tetons").font(.system(size: 25, weight: .medium, design: .serif))
          Text("One editable map   ·   Three workspaces").foregroundStyle(.secondary)
        }
      }
      ForEach(Array(Room.allCases.enumerated()), id: \.offset) { i, item in
        Button {
          s.jump(item)
          s.showGuide = false
        } label: {
          HStack(spacing: 15) {
            Image(systemName: item.icon).font(.title2).foregroundStyle(.tint).frame(width: 30)
            VStack(alignment: .leading, spacing: 4) {
              Text(item.rawValue).bold()
              Text(
                [
                  "Choose the Snake River stroke, try a new width, then Ask for a preview. Edit the color to test recovery.",
                  "Drag Jenny Lake, rotate it or pin it. Sketch a route and move the sun over the relief.",
                  "Compare two titles at the same scale. Apply one, review the credit and export your page.",
                ][i]
              ).foregroundStyle(.secondary).multilineTextAlignment(.leading)
            }
            Spacer()
            Text("⌘\(i+1)").foregroundStyle(.secondary)
          }.contentShape(Rectangle())
        }.buttonStyle(.plain)
      }
      Divider()
      Text(
        "Ask is a scripted demonstration. No model or network is used. Changes last until you quit or reset. Export saves a PNG of the committed page."
      ).font(.callout)
      Text("USGS 3DEP, NHD and GNIS · Illustrative route and lettering. For design review only.")
        .font(.caption).foregroundStyle(.secondary)
      HStack {
        Spacer()
        Button("Done") { s.showGuide = false }.keyboardShortcut(.defaultAction)
      }
    }.padding(25).frame(width: 496)
  }
}
struct Composer: View {
  @Bindable var s: Studio
  let item: Subject
  @FocusState private var focus: Bool
  var body: some View {
    VStack(alignment: .leading, spacing: 11) {
      HStack {
        Label("Ask", systemImage: "sparkles").bold()
        Text("Scripted preview").font(.caption).foregroundStyle(.secondary)
        Spacer()
        Button("Dismiss", systemImage: "xmark") { s.ask = nil }.labelStyle(.iconOnly).buttonStyle(
          .plain)
      }
      Text(item.name).fontWeight(.medium).foregroundStyle(.tint)
      TextField("Describe an adjustment", text: $s.draft, axis: .vertical).textFieldStyle(.plain)
        .lineLimit(1...3).font(.system(size: 15)).focused($focus).disabled(s.running)
      Divider()
      if let info = s.info { Text(info).foregroundStyle(.secondary) }
      HStack {
        Text(hint).font(.caption).foregroundStyle(.secondary)
        Spacer()
        if s.running {
          ProgressView().controlSize(.small)
          Button("Stop") { s.stop() }
        } else {
          Button("Preview") { s.prepare() }.buttonStyle(.borderedProminent).keyboardShortcut(
            .defaultAction
          ).disabled(s.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
      }
    }.padding(17).frame(width: 443).glassEffect(
      .regular.tint(s.room == .drawing ? .black.opacity(0.52) : .clear), in: .rect(cornerRadius: 20)
    ).shadow(color: .black.opacity(0.13), radius: 12, y: 6)
      .task {
        await Task.yield()
        focus = true
      }.onExitCommand { s.ask = nil }
  }
  var hint: String {
    switch item {
    case .river: "Try “thinner” or a width in pt. Color is preserved."
    case .label: "Try “level” or an angle in degrees. Moves one label."
    case .light: "Try “softer” or a contrast percentage."
    case .title: "Compare title B at a size between 16 and 34 pt."
    }
  }
}
struct Review: View {
  @Bindable var s: Studio
  let proposal: Proposal
  var description: String {
    switch proposal.subject {
    case .river(let t): "Stroke   \(t.width(proposal.original).tenth) → \(proposal.value.tenth) pt"
    case .label(let i):
      "Move one label   ·   \(proposal.original.letters[i].angle.whole)° → \(proposal.value.whole)°"
    case .light: "Contrast   \((proposal.value*100).whole)%"
    case .title: "Title  \(s.selected.rawValue)   ·   \(s.heading.size) pt"
    }
  }
  var body: some View {
    HStack(spacing: 12) {
      Image(systemName: s.stale ? "exclamationmark.triangle" : "eye")
      VStack(alignment: .leading, spacing: 3) {
        Text(s.stale ? "Map changed" : proposal.subject.name).fontWeight(.semibold).lineLimit(1)
        Text(s.stale ? "Keep your edits and update this preview." : description).font(.caption)
          .foregroundStyle(.secondary)
      }
      if !s.stale && proposal.subject != .title {
        Picker(
          "Compare", selection: Binding(get: { proposal.before }, set: { s.compare?.before = $0 })
        ) {
          Text("Before").tag(true)
          Text("After").tag(false)
        }.labelsHidden().pickerStyle(.segmented).fixedSize()
      }
      Button("Park") { s.parkPreview() }
      Button("Discard") { s.discardPreview() }
      if s.stale {
        Button("Re-prepare") { s.reprepare() }.buttonStyle(.borderedProminent)
      } else {
        Button("Apply") { s.apply() }.buttonStyle(.borderedProminent).disabled(proposal.before)
      }
    }.padding(12).glassEffect(.regular, in: .rect(cornerRadius: 19)).shadow(
      color: .black.opacity(0.12), radius: 10, y: 5)
  }
}
