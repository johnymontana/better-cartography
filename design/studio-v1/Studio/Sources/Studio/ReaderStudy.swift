import SwiftUI

// Run the existing three-room study by default. The two Reader references also render
// offscreen so the same SwiftUI view produces the checked-in boards without moving a window.
@main enum StudioEntry {
  @MainActor static func main() throws {
    let arguments = Array(CommandLine.arguments.dropFirst())
    if arguments.first == "--capture-reader" {
      _ = NSApplication.shared.setActivationPolicy(.prohibited)
      for study in ReaderStudy.allCases {
        let renderer = ImageRenderer(content: ReaderBoard(study: study))
        renderer.scale = 2
        guard let cg = renderer.cgImage,
          let png = NSBitmapImageRep(cgImage: cg).representation(using: .png, properties: [:])
        else { throw CocoaError(.fileWriteUnknown) }
        try png.write(to: URL(filePath: "boards/\(study.rawValue).png"), options: .atomic)
        print("\(study.rawValue) · \(cg.width) × \(cg.height)")
      }
    } else if arguments.first == "--demo" {
      guard let key = arguments.dropFirst().first, ReaderStudy(rawValue: key) != nil else {
        print("Use --demo 20-publish or --demo 21-field-import")
        exit(2)
      }
      ReaderPrototype.main()
    } else {
      StudioPrototype.main()
    }
  }
}

private enum ReaderStudy: String, CaseIterable {
  case publish = "20-publish"
  case field = "21-field-import"
}

private struct ReaderPrototype: App {
  var body: some Scene {
    Window("Tetons", id: "reader-study") {
      ScrollView([.horizontal, .vertical]) {
        ReaderBoard(
          study: CommandLine.arguments[2] == ReaderStudy.field.rawValue ? .field : .publish)
      }
    }
    .defaultSize(width: 1440, height: 900)
  }
}

private let ink = Color(ink: 0x232829)
private let muted = Color(ink: 0x565c60)
private let blue = Color(ink: 0x0069d4)
private let green = Color(ink: 0x146652)
private let amber = Color(ink: 0x985000)
private let desk = Color(ink: 0x505356)
private let panel = Color(ink: 0xf6f6f8)

private struct ReaderBoard: View {
  let study: ReaderStudy
  var publish: Bool { study == .publish }
  @State private var water = true
  @State private var towns = false
  @State private var accepted = true
  @State private var points = false
  @State private var photos = false

  var body: some View {
    VStack(spacing: 0) {
      HStack(spacing: 13) {
        Image(systemName: "map").font(.title2).foregroundStyle(muted)
        VStack(alignment: .leading, spacing: 3) {
          Text("Tetons").font(.headline)
          Text(publish ? "Proof Room" : "Workbench").foregroundStyle(muted)
        }
        Spacer()
        Label("Design study", systemImage: "rectangle.dashed").foregroundStyle(muted)
      }.padding(.horizontal, 24).frame(height: 66)
        .overlay {
          Label(
            publish ? "Publish to Reader" : "Import field data",
            systemImage: publish ? "square.and.arrow.up" : "square.and.arrow.down"
          )
          .font(.system(size: 15, weight: .semibold))
          .padding(.horizontal, 18).padding(.vertical, 9).background(.white, in: Capsule())
        }
      Divider()
      HStack(spacing: 0) {
        VStack(spacing: 0) {
          if publish { comparison } else { trackMap }
          HStack {
            Label(
              publish ? "Linked views   ·   1 : 174,000" : "WGS 84   ·   EPSG:4326",
              systemImage: publish ? "link" : "globe.americas")
            Spacer()
            Text(
              publish
                ? "PM-10, PM-18, PM-20–22, PM-24–25    ·    Partial preview only"
                : "RD-20, PM-27, PM-28    ·    Review only    ·    Document unchanged")
          }.font(.system(size: 13, weight: .medium))
            .padding(.horizontal, 23).frame(height: 46).background(Color(ink: 0x313335))
        }.frame(maxWidth: .infinity, maxHeight: .infinity)
          .foregroundStyle(.white).background(desk)
        VStack(alignment: .leading, spacing: 0) {
          if publish { profile } else { changes }
          Spacer(minLength: 8)
          Divider()
          Text(publish ? "Publish Edition 6…" : "Import Field Data")
            .font(.headline).foregroundStyle(.white)
            .frame(maxWidth: .infinity).frame(height: 38)
            .background(publish && !accepted ? muted : blue, in: RoundedRectangle(cornerRadius: 10))
            .padding(18)
        }.frame(width: publish ? 366 : 410)
      }
    }.frame(width: 1440, height: 900)
      .background(panel).foregroundStyle(ink)
      .font(.system(size: 14)).environment(\.colorScheme, .light)
  }

  private var comparison: some View {
    HStack(alignment: .top, spacing: 28) {
      preview(false)
      preview(true)
    }.padding(.horizontal, 39)
      .frame(maxHeight: .infinity)
  }

  private func preview(_ reader: Bool) -> some View {
    var art = Art()
    if reader && !water {
      art.hidden = [.rivers, .lakes]
      art.letters = []
    }
    return VStack(alignment: .leading, spacing: 12) {
      HStack {
        Text(reader ? "Recipient preview" : "Document").fontWeight(.semibold)
        Spacer()
        Text(reader ? "Edition 6   ·   Partial" : "Tetons   ·   Fixed view")
      }
      VStack(spacing: 0) {
        MapArt(art: art, view: .sheet, proof: true, showTowns: !reader || towns)
          .frame(width: 484, height: 644)
        Text("U.S. Geological Survey    ·    3DEP, NHD & GNIS")
          .font(.system(size: 12, weight: .medium))
          .foregroundStyle(ink).frame(width: 484, height: 28)
          .background(Color(ink: 0xfbf9ef))
      }.shadow(color: .black.opacity(0.24), radius: 9, y: 4)
    }.frame(width: 484)
  }

  private var profile: some View {
    Group {
      section("Publish profile", "doc.text") {
        card {
          row("High country", "Edition 5 · Outdated", tint: amber)
          row("Sheet", "Tetons · Fixed view")
          row("Density & quality", "12 px/pt · High")
          row("Estimated size", "15–28 MB")
        }
        detail(
          "On a 3× phone, detail stays sharp to 4×. Zoom stops at 8×. Relief uses a 30 m source.")
      }
      section("Reader groups", "square.3.layers.3d") {
        HStack {
          Text("Group").frame(maxWidth: .infinity, alignment: .leading)
          Text("Default").frame(width: 72)
          Text("Preview").frame(width: 66)
        }.font(.caption).foregroundStyle(muted).padding(.horizontal, 12)
        card {
          groupRow("Lakes and rivers", $water)
          groupRow("Towns", $towns)
        }
        detail(
          "Other layers stay on. Hiding a group removes its labels and leaves the others in place.")
      }
      section("Findings", "checklist") {
        card {
          row("Retained", "USGS credit", tint: green)
          row("Transformed", "Relief to pixels", tint: amber)
          row("Omitted", "River IDs", tint: amber)
        }
        detail("Only lake and river names appear on tap. Reader 1.0 required · Unreleased.")
        check("Accept changes and omissions", $accepted)
      }
    }
  }

  private func groupRow(_ name: String, _ visible: Binding<Bool>) -> some View {
    HStack {
      Text(name).frame(maxWidth: .infinity, alignment: .leading)
      Text("On").frame(width: 72)
      Button {
        visible.wrappedValue.toggle()
      } label: {
        Image(systemName: visible.wrappedValue ? "eye" : "eye.slash")
          .foregroundStyle(visible.wrappedValue ? blue : muted).frame(width: 66, height: 25)
      }.buttonStyle(.plain).accessibilityLabel("Show \(name) in preview")
    }.frame(height: 32)
  }

  private var trackMap: some View {
    VStack(spacing: 12) {
      HStack {
        Label(
          "Cascade Canyon   ·   1 track",
          systemImage: "point.topleft.down.to.point.bottomright.curvepath")
        Spacer()
        Text("2 mapped notes    ·    1 page note in table")
      }.fontWeight(.medium)
      ZStack(alignment: .bottomLeading) {
        MapArt(art: Art(hidden: [.route]), view: .draw)
        GeometryReader { geometry in
          let view = MapScale(geometry.size, .draw)
          let trail = MapArt(art: Art(), view: .draw).route().applying(
            CGAffineTransform(
              a: view.scale, b: 0, c: 0, d: view.scale,
              tx: view.offset.x, ty: view.offset.y))
          trail.stroke(.white, style: StrokeStyle(lineWidth: 7, lineJoin: .round))
          trail.stroke(blue, style: StrokeStyle(lineWidth: 4, lineJoin: .round))
          marker("1", at: view.screen(CGPoint(x: 567, y: 568)))
          marker("2", at: view.screen(CGPoint(x: 375, y: 498)))
        }
        VStack(alignment: .leading, spacing: 8) {
          Text("02    /    Revised note").fontWeight(.semibold).foregroundStyle(blue)
          Text("Footbridge moved upstream").font(.system(size: 17, weight: .medium))
          Text("11:42 MDT    ·    GPS ±8 m    ·    1 photo").foregroundStyle(muted)
        }.foregroundStyle(ink).padding(18)
          .background(.white, in: RoundedRectangle(cornerRadius: 13))
          .shadow(color: .black.opacity(0.14), radius: 6, y: 2).padding(22)
      }.clipped()
        .shadow(color: .black.opacity(0.2), radius: 8, y: 4)
    }.padding(32)
  }

  private func marker(_ name: String, at point: CGPoint) -> some View {
    Text(name).font(.headline).foregroundStyle(.white)
      .frame(width: 28, height: 28).background(blue, in: Circle())
      .overlay(Circle().stroke(.white, lineWidth: 2))
      .shadow(color: .black.opacity(0.22), radius: 3, y: 2)
      .position(point)
  }

  private var changes: some View {
    Group {
      section("Cascade Canyon.bcfield", "doc.badge.clock") {
        card {
          row("Target", "Tetons.bcarto · Match", tint: green)
          row("Recorded on", "Edition 3")
          row("Last published", "Edition 5")
        }
        detail("14 Aug 2026   ·   09:14–14:28 MDT\n43.74–43.80° N    /    110.84–110.72° W")
      }
      section("Field data", "square.3.layers.3d") {
        card {
          row("Field notes", "1 new · 1 revised")
          row("Field tracks", "1 new · 4,218 points")
          row("Field page notes", "1 new · Table only")
        }
        detail("The page note belongs to the original sheet in edition 3. It stays off the map.")
        check("Add Field track points as a layer", $points)
        check("Save 1 photo to a folder…", $photos)
      }
      section("Before import", "arrow.uturn.backward.circle") {
        detail(
          "Existing review statuses stay intact. Importing this file again adds no duplicates.")
        detail(
          "One Undo removes the additions and restores the earlier note. Photos stay outside the document."
        )
      }
    }
  }

  private func section<Content: View>(
    _ name: String, _ icon: String, @ViewBuilder content: () -> Content
  ) -> some View {
    VStack(alignment: .leading, spacing: 11) {
      Label(name, systemImage: icon).font(.system(size: 16, weight: .semibold))
      content()
    }.padding(19).frame(maxWidth: .infinity, alignment: .leading)
      .overlay(alignment: .bottom) { Divider() }
  }

  private func card<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
    VStack(spacing: 0) { content() }.padding(.horizontal, 12).padding(.vertical, 5)
      .background(.white, in: RoundedRectangle(cornerRadius: 11))
      .overlay(RoundedRectangle(cornerRadius: 11).stroke(ink.opacity(0.1)))
  }

  private func row(_ name: String, _ value: String, tint: Color = ink) -> some View {
    HStack {
      Text(name)
      Spacer()
      Text(value).fontWeight(.medium).foregroundStyle(tint)
    }.frame(height: 31)
  }

  private func detail(_ text: String) -> some View {
    Text(text).font(.system(size: 13)).foregroundStyle(muted)
      .lineSpacing(3).fixedSize(horizontal: false, vertical: true)
  }

  private func check(_ name: String, _ selected: Binding<Bool>) -> some View {
    Button {
      selected.wrappedValue.toggle()
    } label: {
      HStack {
        Image(systemName: selected.wrappedValue ? "checkmark.square.fill" : "square")
          .foregroundStyle(selected.wrappedValue ? blue : muted)
        Text(name)
      }.frame(height: 24)
    }.buttonStyle(.plain)
  }
}
