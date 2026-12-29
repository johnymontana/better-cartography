import SwiftUI

struct DrawingBoard: View {
  @Bindable var s: Studio
  var body: some View {
    ZStack(alignment: .leading) {
      InteractiveMap(s: s, focus: true)
      VStack(spacing: 6) {
        ForEach(FocusTool.allCases) { tool in
          Button {
            s.choose(tool)
          } label: {
            Image(systemName: tool.symbol).font(.system(size: 16, weight: .medium))
              .frame(width: 35, height: 35).contentShape(Circle())
              .background(s.tool == tool ? Color.accentColor : .clear, in: .circle)
          }.buttonStyle(.plain).help(tool.rawValue).accessibilityLabel(tool.rawValue)
        }
        Divider().frame(width: 22)
        Button {
          let options = [0xc44628, 0x174e70, 0x3e674a, 0x653856]
          let index = (options.firstIndex(of: s.art.routeInk) ?? -1) + 1
          s.edit("Route color") { $0.routeInk = options[index % options.count] }
        } label: {
          Circle().fill(Color(ink: s.art.routeInk)).overlay(
            Circle().stroke(.white.opacity(0.8), lineWidth: 1.5)
          ).frame(width: 21, height: 21).padding(7)
        }
        .buttonStyle(.plain).help("Cycle route color").accessibilityLabel("Change route color")
      }.padding(6).glassEffect(.regular.tint(.black.opacity(0.52)), in: .capsule).padding(18)
    }
  }
}
struct InteractiveMap: View {
  @Bindable var s: Studio
  let focus: Bool
  @State private var origin: CGPoint?
  @State private var initial: Double?
  @State private var moveStart: CGPoint?
  @State private var isPanning = false
  @State private var highlighted = false
  var port: Viewport {
    get { focus ? s.board : s.work }
    nonmutating set { if focus { s.board = newValue } else { s.work = newValue } }
  }
  var body: some View {
    GeometryReader { geo in
      let size = geo.size
      let m = MapScale(size, port)
      let a = s.visible
      ZStack {
        MapArt(
          art: a, view: port, highlight: !focus && (highlighted || s.scope == .rows) ? s.rows : []
        )
        .contentShape(Rectangle())
        .gesture(pan(m))
        .simultaneousGesture(
          SpatialTapGesture().onEnded { tap in
            let p = m.map(tap.location)
            if focus && s.tool == .route && !s.art.hidden.contains(.route) {
              s.edit("Extend study route") { $0.extensions.append(p) }
            } else if !focus {
              pick(p, m)
            }
          })
        if focus && s.tool == .label && !a.hidden.contains(.lettering) && !s.activeReview {
          ForEach(a.letters.indices, id: \.self) { i in
            labelHandle(i, m)
          }
        }
        topBar(m)
        bottomTools(m)
        if focus && !s.activeReview && s.ask == nil {
          if s.tool == .label && !a.hidden.contains(.lettering) {
            let p = m.screen(a.letters[s.label].point)
            if p.x > -30 && p.x < size.width + 30 && p.y > 0 && p.y < size.height {
              LetterPanel(s: s).position(
                x: min(max(p.x, 317), size.width - 276),
                y: p.y > size.height - 157 ? p.y - 105 : p.y + 109)
            } else {
              Button("Locate \(a.letters[s.label].id)", systemImage: "scope") {
                s.board.center = a.letters[s.label].point
              }
              .buttonStyle(.glass).position(x: size.width / 2, y: size.height - 70)
            }
          } else if s.tool == .light {
            VStack {
              HStack {
                Spacer()
                ReliefControls(s: s).frame(width: 238).padding(15).glassEffect(
                  .regular.tint(.black.opacity(0.52)), in: .rect(cornerRadius: 20))
              }
              Spacer()
            }.padding(.top, 68).padding(.trailing, 22)
          } else if s.tool == .route {
            VStack {
              Spacer()
              HStack(spacing: 12) {
                Text("Study route").bold()
                Text("\(s.art.extensions.count) new points").foregroundStyle(.secondary)
                Button("Remove last") { s.edit("Shorten route") { $0.extensions.removeLast() } }
                  .disabled(s.art.extensions.isEmpty)
                Button("Done") { s.choose(.pan) }.buttonStyle(.borderedProminent)
              }.padding(12).glassEffect(
                .regular.tint(.black.opacity(0.52)), in: .rect(cornerRadius: 18))
            }.padding(.bottom, 25)
          }
        }
      }
      .clipped().coordinateSpace(name: "map")
      .simultaneousGesture(
        MagnifyGesture().onChanged { mag in
          if initial == nil { initial = port.zoom }
          port.zoom = ((initial ?? 1) * mag.magnification).clamped(0.85, 4)
        }.onEnded { _ in initial = nil })
    }
  }
  func pick(_ point: CGPoint, _ map: MapScale) {
    if !s.art.hidden.contains(.rivers) {
      let d = 12 / map.scale
      if let row = Geography.sample.rivers.first(where: {
        $0.path.strokedPath(.init(lineWidth: d)).contains(point)
      }) {
        s.rows = [row.id]
        s.named = row.name
        s.scope = .rows
        s.layer = .rivers
        s.search = row.name
        s.showTable = true
        s.tab = .style
        return
      }
    }
    if !s.art.hidden.contains(.lakes),
      Geography.sample.lakes.contains(where: { $0.path.contains(point) })
    {
      s.layer = .lakes
      s.tab = .style
    }
  }
  func pan(_ m: MapScale) -> some Gesture {
    DragGesture(minimumDistance: 4, coordinateSpace: .named("map")).onChanged { v in
      if origin == nil {
        origin = m.center
        isPanning = true
        NSCursor.closedHand.push()
      }
      let start = origin ?? m.center
      port.center = CGPoint(
        x: max(0, min(1000, start.x - v.translation.width / m.scale)),
        y: max(0, min(1380, start.y - v.translation.height / m.scale)))
    }.onEnded { _ in
      port.center = m.center
      origin = nil
      if isPanning {
        NSCursor.pop()
        isPanning = false
      }
    }
  }
  @ViewBuilder func labelHandle(_ i: Int, _ m: MapScale) -> some View {
    let l = s.art.letters[i]
    let point = m.screen(l.point)
    let w = max(50, labelWidth(l) * m.scale + 10)
    let h = max(l.size * 2.5 * m.scale + 6, 24)
    let selected = i == s.label
    let color = l.pinned ? Color.orange : Color(ink: 0x0c80ef)
    ZStack {
      Rectangle().fill(Color.clear).contentShape(Rectangle())
        .gesture(
          DragGesture(minimumDistance: 0, coordinateSpace: .named("map"))
            .onChanged { v in
              s.label = i
              guard !l.pinned else { return }
              if moveStart == nil {
                moveStart = l.point
                s.begin()
              }
              let p = moveStart ?? l.point
              s.art.letters[i].point = CGPoint(
                x: (p.x + v.translation.width / m.scale).clamped(38, 962),
                y: (p.y + v.translation.height / m.scale).clamped(22, 1358))
            }.onEnded { _ in
              moveStart = nil
              s.finish("Move \(l.id)")
            }
        )
        .accessibilityLabel("Select \(l.id)").accessibilityAddTraits(.isButton).accessibilityAction
      { s.label = i }
      if selected {
        Rectangle().stroke(color, lineWidth: 1.5).allowsHitTesting(false)
        ForEach(0..<4, id: \.self) { j in
          Rectangle().fill(.white).overlay(Rectangle().stroke(color, lineWidth: 1.5)).frame(
            width: 7, height: 7
          )
          .offset(x: j % 2 == 0 ? -w / 2 : w / 2, y: j < 2 ? -h / 2 : h / 2).allowsHitTesting(false)
        }
      }
    }.frame(width: w, height: h).rotationEffect(.degrees(l.angle)).position(point)
    if selected && !l.pinned {
      let rad = l.angle * .pi / 180
      let r = h / 2 + 26
      let knob = CGPoint(x: point.x + sin(rad) * r, y: point.y - cos(rad) * r)
      Path { path in
        path.move(to: CGPoint(x: point.x + sin(rad) * h / 2, y: point.y - cos(rad) * h / 2))
        path.addLine(to: knob)
      }.stroke(color, lineWidth: 1.3).allowsHitTesting(false)
      Circle().fill(.white).overlay(Circle().stroke(color, lineWidth: 1.6)).frame(
        width: 11, height: 11
      )
      .padding(8).contentShape(Circle())
      .gesture(
        DragGesture(minimumDistance: 1, coordinateSpace: .named("map")).onChanged { v in
          s.begin()
          let a = atan2(v.location.x - point.x, point.y - v.location.y) * 180 / Double.pi
          s.art.letters[i].angle = a.rounded().clamped(-90, 90)
        }.onEnded { _ in s.finish("Rotate \(l.id)") }
      )
      .help("Drag to rotate").position(knob)
    }
  }
  func topBar(_ m: MapScale) -> some View {
    VStack {
      HStack(alignment: .top) {
        if focus {
          Menu {
            ForEach(FocusTool.allCases) { item in
              Button(item.rawValue, systemImage: item.symbol) { s.choose(item) }
            }
          } label: {
            Label(
              s.tool == .label ? "Names   ›   \(s.art.letters[s.label].id)" : s.tool.rawValue,
              systemImage: s.tool.symbol)
          }.menuStyle(.borderlessButton).fixedSize().padding(.horizontal, 14).frame(height: 32)
            .glassEffect(.regular.tint(.black.opacity(0.52)))
          Spacer()
          VStack(spacing: 0) {
            Text("N").font(.caption.bold())
            Image(systemName: "location.north.fill").font(.title3)
          }
          .foregroundStyle(Color(ink: 0x263835)).shadow(color: .white, radius: 2)
        } else {
          Button {
            if s.layer == .rivers {
              highlighted.toggle()
              if !s.showTable { s.showTable = true }
            } else {
              s.showInspector.toggle()
            }
          } label: {
            HStack(spacing: 7) {
              Image(systemName: s.layer.icon)
              Text(s.layer.rawValue).fontWeight(.medium)
              if s.layer == .rivers {
                Text("›  \(s.filtered.count) matches").foregroundStyle(.secondary)
              }
            }.font(.callout).padding(.horizontal, 13).frame(height: 33)
          }.buttonStyle(.plain).glassEffect().help("Highlight selected reaches on the map")
          Spacer()
        }
      }
      Spacer()
    }.padding(17)
  }
  func bottomTools(_ map: MapScale) -> some View {
    let km = map.scale < 1.45 ? 5.0 : map.scale < 3 ? 2 : 1
    return VStack {
      Spacer()
      HStack(alignment: .bottom) {
        HStack(spacing: 6) {
          Text("0")
          HStack(spacing: 0) {
            ForEach(0..<4, id: \.self) { i in
              Rectangle().fill(i % 2 == 0 ? Color(ink: 0x273534) : .white)
            }
          }
          .frame(width: km * 24.8 * map.scale, height: 5).border(Color(ink: 0x273534))
          Text("\(km.whole) km")
        }.font(.system(size: 10, weight: .medium)).foregroundStyle(Color(ink: 0x202f31)).shadow(
          color: .white, radius: 1
        ).padding(.bottom, 3)
        Spacer()
        HStack(spacing: 7) {
          Button("Zoom out", systemImage: "minus") { s.zoom(0.8) }.labelStyle(.iconOnly)
          Button("\((port.zoom*100).whole)%") { s.home() }.fontWeight(.medium).monospacedDigit()
            .frame(width: 42).help("Reset view")
          Button("Zoom in", systemImage: "plus") { s.zoom(1.25) }.labelStyle(.iconOnly)
        }.buttonStyle(.plain).padding(.horizontal, 13).frame(height: 33).glassEffect()
      }
    }.padding(17)
  }
}
struct LetterPanel: View {
  @Bindable var s: Studio
  @State private var precise = false
  var body: some View {
    let i = s.label
    let l = s.art.letters[i]
    HStack(spacing: 10) {
      Menu(l.id) {
        ForEach(s.art.letters.indices, id: \.self) { n in
          Button(s.art.letters[n].id) { s.selectLabel(n) }
        }
      }.menuStyle(.borderlessButton).fixedSize()
      Divider().frame(height: 17)
      Group {
        Menu {
          ForEach(["Georgia", "Palatino", "Baskerville", "Avenir Next"], id: \.self) { face in
            Button(face) { s.edit("Typeface · " + l.id) { $0.letters[i].font = face } }
          }
        } label: {
          Text(l.font).font(.custom(l.face, size: 14))
        }.menuStyle(.borderlessButton).fixedSize()
        Button(l.size.tenth + " pt   ·   " + l.angle.whole + "°") { precise.toggle() }
          .monospacedDigit()
          .popover(isPresented: $precise) {
            VStack(alignment: .leading, spacing: 13) {
              Text("Lettering · " + l.id).fontWeight(.semibold)
              Stepper(
                "Size    \(l.size.tenth) pt", value: s.bind(\.letters[i].size, "Label size"),
                in: 6...18, step: 0.5)
              Stepper(
                "Angle   \(l.angle.whole)°", value: s.bind(\.letters[i].angle, "Label angle"),
                in: -90...90)
              Stepper(
                "X    \(Double(l.point.x).whole)", value: s.bind(\.letters[i].point.x, "Move name"),
                in: 38...962)
              Stepper(
                "Y    \(Double(l.point.y).whole)", value: s.bind(\.letters[i].point.y, "Move name"),
                in: 22...1358)
              Colors(color: s.bind(\.letters[i].ink, "Lettering ink"))
            }.frame(width: 230).padding()
          }.help("Adjust size, angle, position and ink")
        Button("Reset") { s.edit("Reset " + l.id) { $0.letters[i] = Letter.defaults[i] } }
      }.disabled(l.pinned)
      Button(l.pinned ? "Unpin" : "Pin", systemImage: l.pinned ? "pin.fill" : "pin") {
        s.edit("Pin · " + l.id) { $0.letters[i].pinned.toggle() }
      }
      .labelStyle(.iconOnly).help(l.pinned ? "Unpin label" : "Pin label")
      Divider().frame(height: 17)
      Button("Ask", systemImage: "sparkles") { s.askHere() }.disabled(s.running || s.compare != nil)
    }.buttonStyle(.plain).font(.callout).padding(.horizontal, 15).frame(height: 42).fixedSize()
      .glassEffect(.regular.tint(.black.opacity(0.52)), in: .rect(cornerRadius: 17)).shadow(
        color: .black.opacity(0.12), radius: 9, y: 5)
  }
}
struct ReliefControls: View {
  @Bindable var s: Studio
  var body: some View {
    let a = s.art.azimuth * Double.pi / 180
    VStack(alignment: .leading, spacing: 13) {
      Label("Relief light", systemImage: "sun.max").font(.headline)
      ZStack {
        Circle().fill(
          RadialGradient(
            colors: [.white, Color(white: 0.5), Color(white: 0.12)],
            center: UnitPoint(x: 0.5 + 0.38 * sin(a), y: 0.5 - 0.38 * cos(a)), startRadius: 1,
            endRadius: 130)
        )
        .overlay(Circle().stroke(.secondary.opacity(0.4), lineWidth: 5))
        Text("N").offset(y: -72).font(.caption2)
        Circle().fill(Color(ink: 0xfff6cb)).frame(width: 15, height: 15).shadow(
          color: .yellow.opacity(0.7), radius: 5
        )
        .offset(x: 54 * sin(a), y: -54 * cos(a))
      }.frame(width: 124, height: 124).contentShape(Circle())
        .gesture(
          DragGesture(minimumDistance: 0).onChanged { v in
            s.begin()
            s.art.azimuth = (atan2(v.location.x - 62, 62 - v.location.y) * 180 / Double.pi + 360)
              .truncatingRemainder(dividingBy: 360).rounded()
          }.onEnded { _ in s.finish("Change light direction") }
        )
        .padding(.top, 16).padding(.bottom, 6).frame(maxWidth: .infinity)
      Stepper(
        "Azimuth    \(s.art.azimuth.whole)°", value: s.bind(\.azimuth, "Light direction"),
        in: 0...360, step: 5
      ).monospacedDigit()
      SliderLine(
        s: s, name: "Contrast", value: s.bind(\.contrast, "Relief contrast"), range: 0.6...1.5)
      SliderLine(s: s, name: "Opacity", value: s.bind(\.shadows, "Relief strength"))
      HStack {
        Button("Reset light") {
          s.edit("Reset relief") {
            $0.azimuth = 315
            $0.contrast = 1
            $0.shadows = 1
          }
        }
        Spacer()
        Text("8 light samples").font(.caption).foregroundStyle(.secondary)
      }
    }
  }
}
