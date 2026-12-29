import SwiftUI
import UniformTypeIdentifiers

struct PrintSheet: View {
  let art: Art
  let heading: Heading
  var highlight = false
  var body: some View {
    VStack(alignment: .leading, spacing: 0) {
      HStack {
        Text("WYOMING    /    FIELD SERIES    01")
        Spacer()
        Text("43°44′ N    110°48′ W")
      }
      .font(.system(size: 8.6, weight: .medium)).tracking(1.45)
      Divider().padding(.vertical, 9)
      Text(art.title).font(.custom("Georgia", size: Double(heading.size) * 1.47)).tracking(-1.3)
        .foregroundStyle(Color(ink: heading.ink)).lineLimit(1).minimumScaleFactor(0.45)
        .frame(height: 55, alignment: .bottomLeading)
      Text("Lakes, high country & the Snake River valley").font(
        .custom("Georgia-Italic", size: 13.7)
      ).padding(.top, 7).padding(.bottom, 17)
      MapArt(art: art, view: .sheet, proof: true).frame(maxWidth: .infinity, maxHeight: .infinity)
        .border(Color(ink: 0x594e35).opacity(0.26))
      HStack(spacing: 7) {
        if !art.hidden.contains(.route) {
          Capsule().fill(Color(ink: art.routeInk)).frame(width: 19, height: 3)
          Text("Study route").padding(.trailing, 5)
        }
        if !art.hidden.contains(.rivers) {
          Capsule().fill(Color(ink: art.river)).frame(width: 20, height: 2)
          Text("River").padding(.trailing, 5)
        }
        if !art.hidden.contains(.summits) {
          Text("▲  Summit").foregroundStyle(Color(ink: art.peak))
        }
        Spacer()
        Text("0")
        HStack(spacing: 0) {
          Rectangle().fill(Color(ink: 0x293431))
          Rectangle().fill(.clear)
        }.frame(width: 74, height: 5).border(Color(ink: 0x293431))
        Text("5 km")
      }.font(.system(size: 10.4, weight: .medium)).padding(.vertical, 12)
      Divider()
      HStack {
        Text(
          art.credited ? "U.S. Geological Survey    ·    3DEP, NHD & GNIS" : "Source credit pending"
        )
        Spacer()
        Text("Relief study     /     01").italic()
      }.font(.custom("Georgia", size: 10.2)).frame(height: 27)
        .overlay {
          if highlight && !art.credited {
            Rectangle().stroke(Color.orange, lineWidth: 2).padding(-4)
          }
        }
        .padding(.top, 5)
    }.padding(.horizontal, 25).padding(.vertical, 23).frame(width: 480, height: 672)
      .foregroundStyle(Color(ink: 0x262f2c)).background(Color(ink: 0xfbf9ef))
      .environment(\.colorScheme, .light)
  }
}
@MainActor func exportPage(_ s: Studio) {
  let book = s.art
  let dialog = NSSavePanel()
  dialog.allowedContentTypes = [.png]
  dialog.nameFieldStringValue = "Tetons study.png"
  dialog.title = "Export current page"
  dialog.message =
    "Save the committed page as a 1500 × 2100 pixel PNG. Previews, simulated proof colors and layout guides are excluded."
    + (book.credited ? "" : " The source credit is still pending.")
  guard let window = NSApp.keyWindow ?? NSApp.mainWindow else {
    s.message("Open the study window first.")
    return
  }
  dialog.beginSheetModal(for: window) { response in
    guard response == .OK, let url = dialog.url else { return }
    do {
      let render = ImageRenderer(content: PrintSheet(art: book, heading: book.heading))
      render.scale = 1500 / 480
      guard let bit = render.cgImage,
        let bytes = NSBitmapImageRep(cgImage: bit).representation(using: .png, properties: [:])
      else {
        throw CocoaError(.fileWriteUnknown)
      }
      try bytes.write(to: url, options: .atomic)
      s.message("Saved " + url.lastPathComponent)
    } catch { s.message("Export failed · " + error.localizedDescription) }
  }
}
struct ProofRoom: View {
  @Bindable var s: Studio
  @State private var side = 1
  var pair: Bool { s.printing || !s.applied }
  var body: some View {
    GeometryReader { geo in
      let inspector = geo.size.width < 1030 ? 252.0 : 295.0
      let single = geo.size.width - inspector < 660
      HStack(spacing: 0) {
        VStack(spacing: 0) {
          HStack(spacing: 12) {
            Label(pair ? "Linked views" : "Current page", systemImage: pair ? "link" : "doc")
              .fontWeight(.medium)
            Spacer()
            if pair && single {
              Button("Flip", systemImage: "rectangle.2.swap") { side = 1 - side }
            }
            Picker("Detail", selection: $s.detail) {
              ForEach(Detail.allCases, id: \.self) { t in Text(t.rawValue).tag(t) }
            }.pickerStyle(.segmented).labelsHidden().fixedSize()
          }.padding(.horizontal, 20).frame(height: 51)
          GeometryReader { g in
            let showTwo = pair && !single
            let w = min(
              (g.size.height - 85) / 1.4, (g.size.width - (showTwo ? 76 : 44)) / (showTwo ? 2 : 1))
            HStack(spacing: 25) {
              if s.printing {
                if showTwo || side == 0 { paper("Document colors", style: s.art.heading, w: w) }
                if showTwo || side == 1 {
                  paper("Proof  ·  Simulation", style: s.art.heading, w: w, simulate: true)
                }
              } else if s.applied {
                paper("Page 1  ·  " + s.art.heading.summary, style: s.art.heading, w: w)
              } else {
                if showTwo || side == 0 {
                  let original = s.selected == .original
                  paper(
                    original ? "Original" : "A", style: original ? s.art.heading : s.a, w: w,
                    option: original ? .original : .a)
                }
                if showTwo || side == 1 { paper("B", style: s.b, w: w, option: .b) }
              }
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
          }.background(Color(ink: 0x515456)).environment(\.colorScheme, .dark)
        }
        Divider()
        VStack(spacing: 0) {
          Picker("Review mode", selection: $s.printing) {
            Text("Treatments").tag(false)
            Text("Print review").tag(true)
          }.pickerStyle(.segmented).labelsHidden().padding(14)
            .disabled(s.activeReview)
          Divider()
          ScrollView {
            VStack(alignment: .leading, spacing: 15) {
              if s.printing { printOptions } else if s.applied { current } else { treatments }
            }.padding(16).frame(maxWidth: .infinity, alignment: .leading)
          }
          Divider()
          actions.padding(15)
        }.frame(width: inspector)
      }
    }
    .onChange(of: s.selected) { _, choice in side = choice == .b ? 1 : 0 }
    .onChange(of: s.printing) { _, on in
      s.detail = .fit
      side = on || s.selected == .b ? 1 : 0
    }
  }
  func paper(
    _ name: String, style: Heading, w: CGFloat, option: Treatment? = nil, simulate: Bool = false
  ) -> some View {
    let selected = s.selected == option
    let h = w * 1.4
    let mul: Double =
      switch s.detail {
      case .fit: 1
      case .title: 1.35
      case .map: 2.2
      case .source: 1.82
      }
    let anchor: UnitPoint =
      switch s.detail {
      case .fit: .center
      case .title: .topLeading
      case .map: UnitPoint(x: 0.57, y: 0.51)
      case .source: .bottomLeading
      }
    let plateWash = Color(
      red: s.plates.contains("Cyan") ? 1 : 0, green: s.plates.contains("Magenta") ? 1 : 0,
      blue: s.plates.contains("Yellow") ? 1 : 0)
    return VStack(alignment: .leading, spacing: 10) {
      HStack {
        Text(name).fontWeight(.semibold)
        if option != nil && w > 230 { Text(style.summary).foregroundStyle(.secondary) }
        Spacer()
        if selected { Label("Selected", systemImage: "checkmark.circle.fill").font(.caption) }
      }.font(.callout).lineLimit(1).foregroundStyle(.white)
      PrintSheet(art: s.art, heading: style, highlight: s.printing)
        .scaleEffect(w / 480)
        .frame(width: w, height: h)
        .scaleEffect(mul, anchor: anchor)
        .clipped()
        .saturation(simulate ? 0.68 : 1)
        .contrast(simulate ? (s.plates.contains("Black") ? 0.67 : 0.94) : 1)
        .overlay { if simulate { plateWash.opacity(0.4).blendMode(.screen) } }
        .compositingGroup()
        .overlay {
          if selected { Rectangle().stroke(Color(ink: 0x6fb9ff), lineWidth: 2).padding(-4) }
        }
        .shadow(color: .black.opacity(0.28), radius: 13, y: 8)
    }.frame(width: w).contentShape(Rectangle())
      .onTapGesture { if let option { s.selected = option } }
  }
  var treatments: some View {
    VStack(alignment: .leading, spacing: 13) {
      Text("Title treatments").font(.title3.weight(.semibold))
      Text("Compare headline sizes without moving the map or its labels.").foregroundStyle(
        .secondary)
      ForEach(Treatment.allCases, id: \.self) { t in
        let item = t == .original ? s.art.heading : (t == .a ? s.a : s.b)
        let chosen = s.selected == t
        Button {
          s.selected = t
        } label: {
          HStack(spacing: 10) {
            Text("Aa").font(.custom("Georgia", size: Double(item.size) * 0.86)).foregroundStyle(
              Color(ink: item.ink)
            ).frame(width: 43, height: 43).background(
              Color(ink: 0xfbf8ec), in: .rect(cornerRadius: 6))
            VStack(alignment: .leading, spacing: 3) {
              Text(t == .original ? "Original" : "Treatment " + t.rawValue).fontWeight(.medium)
              Text(item.summary).font(.caption).foregroundStyle(.secondary)
            }
            Spacer(minLength: 1)
            if chosen { Image(systemName: "checkmark.circle.fill").foregroundStyle(.tint) }
          }.padding(9).frame(maxWidth: .infinity).background(
            chosen ? Color.accentColor.opacity(0.12) : Color(nsColor: .textBackgroundColor),
            in: .rect(cornerRadius: 10)
          )
          .overlay(
            RoundedRectangle(cornerRadius: 10).stroke(
              chosen ? Color.accentColor : Color.gray.opacity(0.12)))
        }.buttonStyle(.plain)
      }
      if s.selected != .original {
        Stepper(
          "Size   \(s.heading.size) pt", value: s.selected == .a ? $s.a.size : $s.b.size,
          in: 16...34)
        Button("Switch title ink", systemImage: "paintpalette") {
          let val = s.heading.ink == 0x283b39 ? 0x1d6071 : 0x283b39
          if s.selected == .a { s.a.ink = val } else { s.b.ink = val }
        }.buttonStyle(.link)
      }
      Divider()
      Text("From the current page").fontWeight(.semibold)
      LabeledContent("Size", value: "\(s.art.heading.size) → \(s.heading.size) pt")
      LabeledContent("Fill", value: s.heading.colorName)
      Label("Map and labels unchanged", systemImage: "checkmark.shield").font(.callout)
        .foregroundStyle(.secondary)
      Button("Ask about title", systemImage: "sparkles") { s.askHere() }.buttonStyle(.link)
        .disabled(s.compare != nil || s.running)
    }
  }
  var current: some View {
    VStack(alignment: .leading, spacing: 14) {
      Label("Current page", systemImage: "checkmark.circle").font(.headline)
      TextField("Title", text: s.bind(\.title, "Edit title")).textFieldStyle(.roundedBorder)
      Text(s.art.heading.summary)
      Button("Compare again") {
        s.applied = false
        s.selected = .b
      }
      Divider()
      Text(
        "All three workspaces share this map. A title edit leaves the map and placement overrides intact."
      ).foregroundStyle(.secondary)
    }
  }
  var printOptions: some View {
    VStack(alignment: .leading, spacing: 13) {
      Text("Print review").font(.title3.bold())
      Label("Simulation only", systemImage: "eye").foregroundStyle(.secondary)
      LabeledContent("Example preset", value: "PDF/X-4")
      LabeledContent("Example profile", value: "PSO Coated v3")
      Text(
        "Compares the committed sheet with an illustrative color shift. No ICC transform or press validation."
      ).font(.callout).foregroundStyle(.secondary)
      Divider()
      Text("Plate visibility").fontWeight(.medium)
      ForEach(["Cyan", "Magenta", "Yellow", "Black"], id: \.self) { p in
        let hidden = s.plates.contains(p)
        Button {
          if hidden { s.plates.remove(p) } else { s.plates.insert(p) }
        } label: {
          HStack {
            Circle().fill(
              p == "Cyan"
                ? Color.cyan : p == "Magenta" ? Color.pink : p == "Yellow" ? Color.yellow : .black
            ).frame(width: 12, height: 12)
            Text(p)
            Spacer()
            Image(systemName: hidden ? "eye.slash" : "eye")
          }.contentShape(Rectangle())
        }.buttonStyle(.plain)
      }
      Text("Visual samples only. The exported PNG includes all colors.").foregroundStyle(.secondary)
        .font(.caption)
      Divider()
      if s.art.credited {
        Label("Credit updated", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
        Button("Locate credit") { s.detail = .source }
      } else {
        VStack(alignment: .leading, spacing: 9) {
          Label("Review source credit", systemImage: "exclamationmark.triangle").fontWeight(.medium)
          Text("The USGS attribution is missing from this page.").font(.callout)
          HStack {
            Button("Locate") { s.detail = .source }
            Button("Update credit") {
              s.edit("Update source credit") { $0.credited = true }
              s.detail = .fit
            }
          }.controlSize(.small)
        }.padding(11).background(Color.orange.opacity(0.14), in: .rect(cornerRadius: 9))
      }
    }
  }
  @ViewBuilder var actions: some View {
    if s.printing {
      Button("Export committed PNG…") { exportPage(s) }.buttonStyle(.borderedProminent)
    } else if s.applied {
      Button("Print review") { s.printing = true }.buttonStyle(.borderedProminent)
    } else if s.activeReview {
      Text("Use the preview controls to apply or discard.").font(.callout).foregroundStyle(
        .secondary)
    } else {
      VStack(alignment: .leading, spacing: 9) {
        Text("Title only · One Undo step").foregroundStyle(.secondary).font(.caption)
        HStack {
          Button("Discard") {
            s.applied = true
            s.detail = .fit
          }
          Spacer()
          Button(s.selected == .original ? "Keep original" : "Apply " + s.selected.rawValue) {
            s.applyTitle()
          }.buttonStyle(.borderedProminent)
        }
      }
    }
  }
}
