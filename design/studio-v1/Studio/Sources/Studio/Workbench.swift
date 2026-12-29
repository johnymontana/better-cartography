import SwiftUI

struct Workbench: View {
  @Bindable var s: Studio
  var body: some View {
    GeometryReader { geo in
      let narrow = geo.size.width < 1100
      let layers = s.showLayers && (!narrow || !s.showInspector)
      HStack(spacing: 0) {
        if layers {
          LayerList(s: s).frame(width: geo.size.width > 1240 ? 228 : 198).background(
            .regularMaterial)
          Divider()
        }
        VStack(spacing: 0) {
          InteractiveMap(s: s, focus: false)
          if s.showTable {
            Divider()
            RiverTable(s: s).frame(height: geo.size.height > 620 ? 183 : 148)
          }
        }.frame(minWidth: 320, maxWidth: .infinity)
        if s.showInspector {
          Divider()
          Inspector(s: s).frame(width: narrow ? 270 : 304)
        }
      }
      .onChange(of: s.showLayers) { _, value in if narrow && value { s.showInspector = false } }
    }
  }
}
struct Swatch: View {
  let art: Art
  let layer: Layer
  var active = false
  var body: some View {
    Group {
      switch layer {
      case .rivers, .route, .contours:
        let value = layer == .route ? art.routeInk : layer == .contours ? 0x93764c : art.river
        Path { p in
          p.move(to: CGPoint(x: 1, y: 12))
          p.addCurve(
            to: CGPoint(x: 23, y: 3), control1: .init(x: 6, y: -6), control2: .init(x: 17, y: 21))
        }.stroke(
          active ? Color.white : Color(ink: value),
          style: StrokeStyle(lineWidth: layer == .contours ? 1 : 2.1, lineCap: .round))
      case .lettering: Text("Aa").font(.custom("Georgia-Italic", size: 16))
      case .summits: Image(systemName: "triangle.fill").font(.system(size: 11))
      case .lakes, .paper:
        RoundedRectangle(cornerRadius: 3).fill(Color(ink: layer == .lakes ? art.lake : art.land))
          .overlay(RoundedRectangle(cornerRadius: 3).stroke(.gray.opacity(0.4))).padding(1)
      case .relief: Image(nsImage: Assets.shades[7]).resizable().clipShape(.rect(cornerRadius: 3))
      }
    }.frame(width: 24, height: 16)
  }
}
struct LayerList: View {
  @Bindable var s: Studio
  var simple = false
  @State private var search = ""
  @State private var closed: Set<String> = []
  let groups: [(String, [Layer])] = [
    ("Lettering", [.lettering, .summits]), ("Recreation", [.route]), ("Water", [.rivers, .lakes]),
    ("Land", [.contours, .relief, .paper]),
  ]
  var body: some View {
    VStack(alignment: .leading, spacing: 11) {
      HStack {
        Text("Layers").font(.system(size: 16, weight: .semibold))
        Spacer()
        Button {
          s.edit("Show all layers") { $0.hidden.removeAll() }
        } label: {
          Image(systemName: "eye")
        }.buttonStyle(.plain).help("Show all layers")
      }.padding(.horizontal, 6)
      HStack(spacing: 5) {
        Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
        TextField("Filter layers", text: $search).textFieldStyle(.plain)
        if !search.isEmpty {
          Button("Clear", systemImage: "xmark.circle.fill") { search = "" }.labelStyle(.iconOnly)
            .buttonStyle(.plain)
        }
      }.padding(7).background(.quaternary.opacity(0.6), in: .rect(cornerRadius: 8))
      ScrollView {
        VStack(alignment: .leading, spacing: 3) {
          ForEach(groups, id: \.0) { title, layers in
            let filtered = layers.filter {
              search.isEmpty || $0.rawValue.localizedCaseInsensitiveContains(search)
            }
            if !filtered.isEmpty {
              Button {
                if closed.contains(title) { closed.remove(title) } else { closed.insert(title) }
              } label: {
                HStack(spacing: 7) {
                  Image(systemName: closed.contains(title) ? "chevron.right" : "chevron.down").font(
                    .system(size: 10, weight: .semibold)
                  ).frame(width: 11)
                  Image(systemName: "folder").foregroundStyle(.tint)
                  Text(title).fontWeight(.medium)
                  Spacer()
                }.padding(.horizontal, 6).padding(.top, 10).padding(.bottom, 3).contentShape(
                  Rectangle())
              }.buttonStyle(.plain)
              if !closed.contains(title) || !search.isEmpty {
                ForEach(filtered) { l in layerRow(l) }
              }
            }
          }
        }
      }
      if !simple {
        Divider()
        Button {
          s.tab = .data
          s.showInspector = true
        } label: {
          VStack(alignment: .leading, spacing: 10) {
            HStack {
              Label("Sources", systemImage: "externaldrive").fontWeight(.semibold)
              Spacer()
              Text("Local").foregroundStyle(.secondary)
            }
            HStack {
              Label("Rivers", systemImage: "tablecells")
              Spacer()
              Text("24 lines")
            }
            HStack {
              Label("USGS 3DEP", systemImage: "mountain.2")
              Spacer()
              Text("30 m")
            }
          }.font(.callout).padding(.horizontal, 6).padding(.bottom, 5).contentShape(Rectangle())
        }.buttonStyle(.plain)
      }
    }.padding(.horizontal, 11).padding(.vertical, 15)
  }
  func layerRow(_ l: Layer) -> some View {
    let active = l == s.layer && !simple
    let hidden = s.art.hidden.contains(l)
    let shield = s.art.protected.contains(l)
    return HStack(spacing: 8) {
      Button {
        s.toggle(l)
      } label: {
        Image(systemName: hidden ? "eye.slash" : "eye").frame(width: 21, height: 28)
      }
      .help((hidden ? "Show " : "Hide ") + l.rawValue).accessibilityLabel(
        (hidden ? "Show " : "Hide ") + l.rawValue)
      Button {
        if simple {
          s.toggle(l)
        } else {
          s.layer = l
          s.tab = .style
          s.showInspector = true
        }
      } label: {
        HStack(spacing: 8) {
          Swatch(art: s.art, layer: l, active: active)
          Text(l.rawValue).lineLimit(1)
          Spacer(minLength: 0)
        }
        .contentShape(Rectangle()).opacity(hidden ? 0.55 : 1)
      }
      Button {
        s.edit((shield ? "Unprotect " : "Protect ") + l.rawValue) {
          if shield { $0.protected.remove(l) } else { $0.protected.insert(l) }
        }
      } label: {
        Image(systemName: shield ? "checkmark.shield.fill" : "shield").font(.callout).opacity(
          shield ? 1 : 0.37
        ).frame(width: 18, height: 24)
      }.help(shield ? "Allow assistant previews" : "Protect from assistant previews")
        .accessibilityLabel("Assistant protection for " + l.rawValue).accessibilityValue(
          shield ? "On" : "Off")
    }.buttonStyle(.plain).padding(.horizontal, 7).frame(height: 33).foregroundStyle(
      active ? Color.white : Color.primary
    )
    .background(active ? Color.accentColor : .clear, in: .rect(cornerRadius: 7))
  }
}
struct RiverTable: View {
  @Bindable var s: Studio
  @State private var highlight = false
  var body: some View {
    let matches = Set(s.filtered.map(\.id))
    VStack(spacing: 0) {
      HStack(spacing: 10) {
        Label("Rivers", systemImage: "tablecells").fontWeight(.semibold)
        HStack(spacing: 5) {
          Image(systemName: "line.3.horizontal.decrease").foregroundStyle(.tint)
          TextField("Filter name or ID", text: $s.search).textFieldStyle(.plain)
          if !s.search.isEmpty {
            Button("Clear filter", systemImage: "xmark.circle.fill") { s.search = "" }.labelStyle(
              .iconOnly
            ).buttonStyle(.plain).foregroundStyle(.secondary)
          }
        }.padding(.horizontal, 8).frame(maxWidth: 195, minHeight: 25).background(
          Color.accentColor.opacity(0.09), in: .rect(cornerRadius: 7))
        Spacer(minLength: 0)
        Button("Locate", systemImage: "scope") { s.locate() }.disabled(s.rows.isEmpty).controlSize(
          .small)
        Button("Close", systemImage: "xmark") { s.showTable = false }.buttonStyle(.plain)
          .labelStyle(.iconOnly)
      }.padding(.horizontal, 13).frame(height: 41)
      Divider()
      HStack(spacing: 0) {
        ForEach(["Name", "GNIS ID", "HUC8"], id: \.self) { column in
          Button {
            if s.sortBy == column {
              s.ascending.toggle()
            } else {
              s.ascending = true
              s.sortBy = column
            }
          } label: {
            HStack(spacing: 6) {
              Text(column)
              if column == s.sortBy {
                Image(systemName: s.ascending ? "arrow.up" : "arrow.down").font(.caption2)
              }
              Spacer()
            }.contentShape(Rectangle())
          }.buttonStyle(.plain).frame(maxWidth: .infinity, alignment: .leading)
        }
        Text("Width").frame(width: 65, alignment: .leading)
      }.font(.caption).fontWeight(.medium).padding(.leading, 16).frame(height: 26).background(
        .quaternary.opacity(0.34))
      Divider()
      ScrollView {
        LazyVStack(spacing: 0) {
          ForEach(s.filtered) { f in
            let picked = s.rows.contains(f.id)
            Button {
              if NSEvent.modifierFlags.contains(.command) {
                if picked { s.rows.remove(f.id) } else { s.rows.insert(f.id) }
              } else {
                s.rows = [f.id]
              }
              s.layer = .rivers
              s.scope = .rows
              s.tab = .style
              if s.rows.count == 1 { s.named = f.name }
            } label: {
              HStack(spacing: 0) {
                Text(f.name).frame(maxWidth: .infinity, alignment: .leading)
                Text(f.gnis).frame(maxWidth: .infinity, alignment: .leading)
                Text(f.huc).frame(maxWidth: .infinity, alignment: .leading)
                Text(s.visible.width(f).tenth + " pt").frame(width: 65, alignment: .leading)
              }.lineLimit(1).padding(.leading, 16).frame(height: 29).contentShape(Rectangle())
            }.buttonStyle(.plain).font(.system(size: 12)).monospacedDigit().background(
              picked ? Color.accentColor.opacity(0.17) : Color.clear)
            Divider()
          }
          if matches.isEmpty { Text("No matches").foregroundStyle(.secondary).padding(8) }
        }
      }
      Divider()
      HStack {
        Text("\(matches.count) of 24 match   ·   \(s.rows.count) selected")
        Spacer()
        Button(s.rows == matches ? "Deselect" : "Select matches") {
          s.rows = s.rows == matches ? [] : matches
          s.layer = .rivers
          s.scope = .rows
        }
        .disabled(matches.isEmpty)
      }.font(.caption).padding(.horizontal, 15).frame(height: 29).buttonStyle(.link)
    }.background(Color(nsColor: .textBackgroundColor))
      .onChange(of: s.search) { _, _ in s.rows.formIntersection(matches) }
  }
}
struct Colors: View {
  @Binding var color: Int
  let palette = [
    0x3f7fbf, 0x145177, 0x317c86, 0x8bc1cd, 0x98b297, 0xdbc593, 0xc44628, 0x423932, 0xf4efdf,
  ]
  var body: some View {
    HStack(spacing: 5) {
      ForEach(palette, id: \.self) { c in
        Button {
          color = c
        } label: {
          Circle().fill(Color(ink: c)).frame(width: 18, height: 18)
            .overlay(Circle().stroke(Color.gray.opacity(0.35)))
            .padding(2).overlay(
              Circle().stroke(color == c ? Color.accentColor : .clear, lineWidth: 2))
        }.buttonStyle(.plain).accessibilityLabel(String(format: "#%06X", c)).help(
          String(format: "#%06X", c))
      }
    }
  }
}
struct SliderLine: View {
  let s: Studio
  let name: String
  let value: Binding<Double>
  var range: ClosedRange<Double> = 0...1
  var pt = false
  var body: some View {
    HStack {
      Text(name)
      Slider(
        value: value, in: range, step: pt ? 0.1 : 0.01,
        onEditingChanged: { start in if start { s.begin() } else { s.finish("Adjust " + name) } }
      ).controlSize(.small).accessibilityLabel(name)
      Text(pt ? value.wrappedValue.tenth + " pt" : (100 * value.wrappedValue).whole + "%")
        .monospacedDigit().font(.callout).frame(minWidth: 40, alignment: .trailing)
    }
  }
}
struct Inspector: View {
  @Bindable var s: Studio
  @State private var more = false
  var body: some View {
    VStack(spacing: 0) {
      Picker("Inspector", selection: $s.tab) {
        ForEach(Tab.allCases, id: \.self) { t in Text(t.rawValue).tag(t) }
      }.pickerStyle(.segmented).labelsHidden().padding(12)
      Divider()
      ScrollView {
        VStack(alignment: .leading, spacing: 15) {
          if s.tab == .style || s.tab == .data {
            HStack {
              Swatch(art: s.art, layer: s.layer)
              Text(s.layer.rawValue).font(.title3.bold())
              Spacer()
              if [.rivers, .lettering, .relief].contains(s.layer) {
                Button("Ask", systemImage: "sparkles") { s.askHere() }.buttonStyle(.link).disabled(
                  s.compare != nil || s.running)
              }
            }
            Text(s.layer.info).foregroundStyle(.secondary).font(.callout)
            Divider()
          }
          switch s.tab {
          case .style: style
          case .data: data
          case .history: history
          case .brief: brief
          }
        }.padding(16).frame(maxWidth: .infinity, alignment: .leading)
      }
    }.background(Color(nsColor: .windowBackgroundColor))
  }
  @ViewBuilder var style: some View {
    if s.art.hidden.contains(s.layer) {
      Button("Show this layer", systemImage: "eye") { s.toggle(s.layer) }
    }
    switch s.layer {
    case .rivers: RiverStyle(s: s)
    case .lakes:
      Text("Fill").bold()
      Colors(color: s.bind(\.lake, "Lake fill"))
    case .summits:
      Text("Markers & elevation").bold()
      Colors(color: s.bind(\.peak, "Summit ink"))
    case .paper:
      Text("Background").bold()
      Colors(color: s.bind(\.land, "Paper color"))
      Text("Reduce relief opacity to see the paper beneath.").foregroundStyle(.secondary)
    case .lettering:
      Text("Water labels").bold()
      ForEach(s.art.letters.indices, id: \.self) { i in
        Button {
          s.inspectLabel(i)
        } label: {
          HStack {
            Text(s.art.letters[i].id).font(.custom(s.art.letters[i].face, size: 15))
            Spacer()
            if s.art.letters[i].pinned { Image(systemName: "pin.fill") }
            Text(s.art.letters[i].size.tenth + " pt").foregroundStyle(.secondary)
            Image(systemName: "chevron.right")
          }.contentShape(Rectangle())
        }.buttonStyle(.plain)
      }
      SliderLine(s: s, name: "Halo", value: s.bind(\.halo, "Label halos"), range: 0...1.7)
    case .contours:
      SliderLine(s: s, name: "Opacity", value: s.bind(\.contourAlpha, "Contour opacity"))
      LabeledContent("Minor interval", value: "100 m")
      LabeledContent("Index interval", value: "500 m")
      Text("Study texture from the same elevation sample as the relief.").foregroundStyle(
        .secondary)
    case .route:
      Text("Stroke").bold()
      Colors(color: s.bind(\.routeInk, "Route ink"))
      SliderLine(
        s: s, name: "Width", value: s.bind(\.routeWidth, "Route width"), range: 0.5...6, pt: true)
      Button("Extend in Drawing Board") {
        s.jump(.drawing)
        s.choose(.route)
      }
    case .relief:
      ReliefControls(s: s)
      Button("Light in Drawing Board") {
        s.jump(.drawing)
        s.choose(.light)
      }
    }
    Divider()
    DisclosureGroup("Layer details", isExpanded: $more) {
      VStack(alignment: .leading, spacing: 11) {
        Text(
          s.art.protected.contains(s.layer)
            ? "Assistant previews protected" : "Assistant previews allowed")
        Text("Use the shield in Layers to change this permission.")
        Button("Show source information") { s.tab = .data }
      }.font(.caption).foregroundStyle(.secondary).padding(.top, 7)
    }
  }
  var data: some View {
    Group {
      Text("Tetons study").font(.headline)
      LabeledContent("Source", value: "Bundled · Local")
      LabeledContent("Extent", value: "0.5° × 0.5°")
      Text("U.S. Geological Survey").bold()
      Text(
        "3DEP elevation, NHD surface water and GNIS place names. The extra lettering, summit markers and study route illustrate the design."
      ).foregroundStyle(.secondary)
      Text("The prototype displays a simplified map of the study area. Do not use for navigation.")
        .font(.callout)
      Button("Inspect river features") {
        s.layer = .rivers
        s.showTable = true
      }
    }
  }
  var history: some View {
    Group {
      Text("Session history").font(.headline)
      HStack {
        Button("Undo") { s.reverse() }.disabled(s.history.isEmpty)
        Button("Redo") { s.reverse(true) }.disabled(s.undone.isEmpty)
      }
      if s.history.isEmpty {
        Text("Edits in all three workspaces appear here.").foregroundStyle(.secondary)
      }
      ForEach(s.history.reversed()) { h in
        Label(h.name, systemImage: "clock.arrow.circlepath").lineLimit(3)
      }
    }
  }
  var brief: some View {
    Group {
      Text("Document brief").font(.headline)
      TextField(
        "What should this map feel like?", text: s.bind(\.brief, "Edit brief"), axis: .vertical
      )
      .lineLimit(3...9).textFieldStyle(.roundedBorder).onSubmit {}.font(
        .system(size: 15, design: .serif))
      Text(
        "Creative direction for this study. Scripted suggestions demonstrate specific adjustments and do not interpret the brief."
      ).font(.callout).foregroundStyle(.secondary)
      Divider()
      Text("Protected layers").fontWeight(.medium)
      ForEach(Layer.allCases) { l in
        Toggle(
          l.rawValue,
          isOn: Binding(
            get: { s.art.protected.contains(l) },
            set: { v in
              s.edit("Protection · " + l.rawValue) {
                if v { $0.protected.insert(l) } else { $0.protected.remove(l) }
              }
            }))
      }
    }
  }
}
struct RiverStyle: View {
  @Bindable var s: Studio
  @State private var expanded = false
  var body: some View {
    let target = s.target
    let set = target.features
    let width = Binding<Double>(
      get: { target.width(s.art) },
      set: { n in
        if s.batch == nil {
          s.edit("Stroke · " + target.text) { $0.setWidth(n, target: target) }
        } else {
          s.art.setWidth(n, target: target)
        }
      })
    VStack(alignment: .leading, spacing: 13) {
      Text("Appearance").fontWeight(.semibold)
      VStack(spacing: 8) {
        Button {
          s.inspectLabel(3)
        } label: {
          HStack {
            Text("Aa").font(.custom("Georgia-Italic", size: 15))
            Text("Names")
            Spacer()
            Text("\(s.art.letters[3].size.tenth) pt").foregroundStyle(.secondary)
            Image(systemName: "chevron.right").font(.caption)
          }
          .contentShape(Rectangle()).padding(.horizontal, 9)
        }.buttonStyle(.plain)
        HStack {
          Swatch(art: s.art, layer: .rivers)
          Text("Stroke")
          Spacer()
          Text(target.width(s.visible).tenth + " pt")
        }.foregroundStyle(.tint).fontWeight(.medium).padding(8)
          .background(Color.accentColor.opacity(0.1), in: .rect(cornerRadius: 6))
      }.padding(6).background(.background, in: .rect(cornerRadius: 9))
      Text("Width applies to").fontWeight(.semibold)
      Picker("Width scope", selection: $s.scope) {
        ForEach(Scope.allCases, id: \.self) { t in Text(t.rawValue).tag(t) }
      }.labelsHidden().frame(maxWidth: .infinity)
      if s.scope == .named {
        Picker("Name", selection: $s.named) {
          ForEach(Array(Set(Geography.sample.rivers.map(\.name))).sorted(), id: \.self) {
            Text($0).tag($0)
          }
        }.labelsHidden().frame(maxWidth: .infinity)
      }
      if set.isEmpty {
        Text("Choose one or more table rows.").foregroundStyle(.secondary)
      } else {
        HStack {
          Text("\(set.count) of 24 lines").foregroundStyle(.secondary)
          Spacer()
          Stepper(width.wrappedValue.tenth + " pt", value: width, in: 0.2...5, step: 0.1)
            .monospacedDigit().fixedSize()
        }
        Slider(
          value: width, in: 0.2...5, step: 0.1,
          onEditingChanged: { on in if on { s.begin() } else { s.finish("Stroke · " + target.text) }
          }
        ).accessibilityLabel("Stroke width")
        if s.scope == .named {
          DisclosureGroup("Name rule", isExpanded: $expanded) {
            Text(
              "CASE WHEN name = '\(s.named)' THEN \(width.wrappedValue.tenth) ELSE \(s.art.riverWidth.tenth) END"
            ).font(.system(size: 11, design: .monospaced)).textSelection(.enabled).padding(.top, 6)
          }
        } else if s.scope == .all {
          Text("Setting a width replaces all reach and name overrides.").font(.caption)
            .foregroundStyle(.secondary)
        } else if Set(set.map { s.art.width($0) }).count > 1 {
          Text("Mixed widths · first value shown").foregroundStyle(.secondary)
        }
      }
      Divider()
      Text("All rivers").fontWeight(.semibold)
      HStack {
        Text("Color")
        Spacer()
        Text(String(format: "#%06X", s.art.river)).monospaced().foregroundStyle(.secondary)
      }
      Colors(color: s.bind(\.river, "River color"))
      SliderLine(s: s, name: "Opacity", value: s.bind(\.riverAlpha, "River opacity"))
      Toggle("Dashed line", isOn: s.bind(\.dashed, "River dashes"))
    }
  }
}
