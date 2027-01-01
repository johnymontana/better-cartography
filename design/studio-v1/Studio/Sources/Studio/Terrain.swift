import CoreText
import SwiftUI

enum Assets {
  static var bundle: Bundle {
    #if SWIFT_PACKAGE
      Bundle.module
    #else
      Bundle.main
    #endif
  }
  @MainActor static let shades = (0..<8).map { i in
    bundle.url(forResource: i == 7 ? "relief" : "light\(i*45)", withExtension: "jpg").flatMap(
      NSImage.init(contentsOf:)) ?? NSImage()
  }
  @MainActor static let contours =
    bundle.url(forResource: "contours", withExtension: "png").flatMap(NSImage.init(contentsOf:))
    ?? NSImage()
}
struct Feature: Decodable, Identifiable, Sendable {
  var id: Int
  var name, gnis, huc: String
  var path: Path
  var origin: CGPoint
  enum Keys: CodingKey { case id, name, gnis, huc, paths }
  init(from decoder: Decoder) throws {
    let r = try decoder.container(keyedBy: Keys.self)
    id = try r.decode(Int.self, forKey: .id)
    name = try r.decode(String.self, forKey: .name)
    gnis = try r.decode(String.self, forKey: .gnis)
    huc = try r.decode(String.self, forKey: .huc)
    let groups = try r.decode([[CGPoint]].self, forKey: .paths)
    path = Path { shape in
      for line in groups { shape.addLines(line) }
    }
    origin = groups.first?.first ?? .zero
  }
  func field(_ key: String) -> String { key == "HUC8" ? huc : (key == "GNIS ID" ? gnis : name) }
}
struct Geography: Decodable, Sendable {
  var rivers, lakes, towns: [Feature]
  static let sample: Geography = {
    guard let url = Assets.bundle.url(forResource: "tetons", withExtension: "json"),
      let data = try? Data(contentsOf: url),
      let map = try? JSONDecoder().decode(Geography.self, from: data)
    else {
      fatalError("Missing Tetons prototype resources. Rebuild with build.sh.")
    }
    return map
  }()
}
struct MapScale {
  var scale: CGFloat
  var center: CGPoint
  var offset: CGPoint
  init(_ size: CGSize, _ view: Viewport) {
    scale = max(size.width / view.width * view.zoom, size.width / 1000, size.height / 1380)
    let halfX = size.width / (2 * scale)
    let halfY = size.height / (2 * scale)
    center = CGPoint(
      x: min(max(view.center.x, halfX), 1000 - halfX),
      y: min(max(view.center.y, halfY), 1380 - halfY))
    offset = CGPoint(x: size.width / 2 - center.x * scale, y: size.height / 2 - center.y * scale)
  }
  func screen(_ p: CGPoint) -> CGPoint {
    CGPoint(x: p.x * scale + offset.x, y: p.y * scale + offset.y)
  }
  func map(_ p: CGPoint) -> CGPoint {
    CGPoint(x: (p.x - offset.x) / scale, y: (p.y - offset.y) / scale)
  }
}
func cgInk(_ hex: Int) -> CGColor {
  CGColor(
    red: CGFloat((hex >> 16) & 255) / 255, green: CGFloat((hex >> 8) & 255) / 255,
    blue: CGFloat(hex & 255) / 255, alpha: 1)
}
func lettering(_ text: String, font: String, size: Double, tracking: Double) -> CTLine {
  let face = CTFontCreateWithName(font as CFString, size, nil)
  let keys: [NSAttributedString.Key: Any] = [
    NSAttributedString.Key(kCTFontAttributeName as String): face,
    NSAttributedString.Key(kCTKernAttributeName as String): tracking,
    NSAttributedString.Key(kCTForegroundColorFromContextAttributeName as String): true,
  ]
  return CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: keys))
}
func labelWidth(_ item: Letter) -> CGFloat {
  CTLineGetTypographicBounds(
    lettering(item.id, font: item.face, size: item.size * 2, tracking: 0.65), nil, nil, nil)
}
func drawType(
  _ c: CGContext, _ text: String, _ x: Double, _ y: Double, _ size: Double, _ ink: Int,
  angle: Double = 0, face: String = "Georgia", tracking: Double = 0, halo: Double = 1.5,
  left: Bool = false
) {
  let line = lettering(text, font: face, size: size, tracking: tracking)
  let w = CTLineGetTypographicBounds(line, nil, nil, nil)
  c.saveGState()
  c.translateBy(x: x, y: y)
  c.rotate(by: angle * .pi / 180)
  c.scaleBy(x: 1, y: -1)
  c.textMatrix = .identity
  let start = CGPoint(x: left ? 0 : -w / 2, y: -size * 0.32)
  if halo > 0 {
    c.setTextDrawingMode(.stroke)
    c.setLineWidth(halo * 2)
    c.setLineJoin(.round)
    c.setStrokeColor(cgInk(0xfffae8))
    c.setAlpha(0.85)
    c.textPosition = start
    CTLineDraw(line, c)
  }
  c.setAlpha(1)
  c.setTextDrawingMode(.fill)
  c.setFillColor(cgInk(ink))
  c.textPosition = start
  CTLineDraw(line, c)
  c.restoreGState()
}
struct MapArt: View {
  let art: Art
  let view: Viewport
  var highlight: Set<Int> = []
  var proof = false
  var showTowns = true
  func route() -> Path {
    Path { p in
      p.move(to: .init(x: 567, y: 568))
      p.addQuadCurve(to: .init(x: 540, y: 558), control: .init(x: 553, y: 582))
      p.addQuadCurve(to: .init(x: 509, y: 549), control: .init(x: 527, y: 534))
      p.addLine(to: .init(x: 495, y: 512))
      p.addQuadCurve(to: .init(x: 441, y: 515), control: .init(x: 457, y: 528))
      for pt in [(420, 518), (406, 505), (389, 507)] { p.addLine(to: .init(x: pt.0, y: pt.1)) }
      p.addQuadCurve(to: .init(x: 375, y: 498), control: .init(x: 376, y: 517))
      p.addQuadCurve(to: .init(x: 356, y: 473), control: .init(x: 374, y: 479))
      for pt in [
        (360, 462), (353, 455), (370, 440), (363, 430), (390, 421), (395, 408), (415, 396),
      ] { p.addLine(to: .init(x: pt.0, y: pt.1)) }
      p.addQuadCurve(to: .init(x: 446, y: 402), control: .init(x: 437, y: 394))
      p.addQuadCurve(to: .init(x: 478, y: 406), control: .init(x: 455, y: 410))
      p.addLine(to: .init(x: 495, y: 419))
      p.addLine(to: .init(x: 516, y: 429))
      p.addQuadCurve(to: .init(x: 527, y: 457), control: .init(x: 536, y: 442))
      for pt in [(517, 474), (511, 495), (495, 512)] { p.addLine(to: .init(x: pt.0, y: pt.1)) }
      if !art.extensions.isEmpty {
        p.move(to: .init(x: 567, y: 568))
        for point in art.extensions { p.addLine(to: point) }
      }
    }
  }
  var body: some View {
    let step = ((art.azimuth + 360).truncatingRemainder(dividingBy: 360)) / 45
    let base = Image(nsImage: Assets.shades[Int(step) % 8])
    let next = Image(nsImage: Assets.shades[(Int(step) + 1) % 8])
    let contour = Image(nsImage: Assets.contours)
    let layers = Geography.sample
    Canvas { context, size in
      let map = MapScale(size, view)
      let crop = CGRect(
        origin: map.map(.zero),
        size: CGSize(width: size.width / map.scale, height: size.height / map.scale))
      context.translateBy(x: map.offset.x, y: map.offset.y)
      context.scaleBy(x: map.scale, y: map.scale)
      let bounds = CGRect(x: 0, y: 0, width: 1000, height: 1380)
      context.fill(
        Path(bounds), with: .color(Color(ink: art.hidden.contains(.paper) ? 0xffffff : art.land)))
      if !art.hidden.contains(.relief) {
        context.drawLayer { ground in
          ground.opacity = art.shadows
          ground.addFilter(.contrast(art.contrast))
          ground.draw(base, in: bounds)
          ground.opacity = art.shadows * (step - floor(step))
          if ground.opacity > 0 { ground.draw(next, in: bounds) }
        }
      }
      if !art.hidden.contains(.contours) {
        context.opacity = art.contourAlpha
        context.draw(contour, in: bounds)
        context.opacity = 1
      }
      if !art.hidden.contains(.rivers) {
        for line in layers.rivers {
          let w = art.width(line) * 1.8
          if highlight.contains(line.id) {
            context.stroke(line.path, with: .color(.white.opacity(0.95)), lineWidth: w + 5)
            context.stroke(
              line.path, with: .color(Color(ink: 0x149dec).opacity(0.45)), lineWidth: w + 3)
          }
          context.stroke(
            line.path, with: .color(Color(ink: art.river).opacity(art.riverAlpha)),
            style: StrokeStyle(
              lineWidth: w, lineCap: .round, lineJoin: .round, dash: art.dashed ? [4, 3] : []))
        }
      }
      if !art.hidden.contains(.lakes) {
        for lake in layers.lakes {
          context.fill(
            lake.path, with: .color(Color(ink: art.lake)), style: FillStyle(eoFill: true))
          context.stroke(lake.path, with: .color(Color(ink: 0x2b7185)), lineWidth: 0.92)
        }
      }
      if !art.hidden.contains(.route) {
        let track = route()
        context.stroke(
          track, with: .color(Color(ink: 0xfff6da)),
          style: StrokeStyle(lineWidth: art.routeWidth + 2.1, lineCap: .round, lineJoin: .round))
        context.stroke(
          track, with: .color(Color(ink: art.routeInk)),
          style: StrokeStyle(lineWidth: art.routeWidth, lineCap: .round, lineJoin: .round))
        let end = art.extensions.last ?? CGPoint(x: 567, y: 568)
        let dot = Path(ellipseIn: CGRect(x: end.x - 5.2, y: end.y - 5.2, width: 10.4, height: 10.4))
        context.fill(dot, with: .color(Color(ink: art.routeInk)))
        context.stroke(dot, with: .color(.white), lineWidth: 1.6)
      }
      context.withCGContext { c in
        let bigger = proof ? 1.07 : 1.0
        if !art.hidden.contains(.summits) {
          for (x, y, name, elev) in [
            (394.0, 575.0, "Grand Teton", "4,199"), (365, 647, "South Teton", "3,814"),
            (447, 317, "Mount Moran", "3,842"), (439, 476, "Teewinot", "3,758"),
            (381, 739, "Static Peak", "3,445"),
          ] {
            guard crop.insetBy(dx: 65, dy: 34).contains(CGPoint(x: x, y: y)) else { continue }
            c.beginPath()
            c.move(to: .init(x: x, y: y - 6))
            c.addLine(to: .init(x: x + 6, y: y + 5))
            c.addLine(to: .init(x: x - 6, y: y + 5))
            c.closePath()
            c.setStrokeColor(cgInk(0xfffaea))
            c.setLineWidth(1.8)
            c.setFillColor(cgInk(art.peak))
            c.drawPath(using: .fillStroke)
            drawType(c, name, x, y - 19, (name == "Grand Teton" ? 20 : 16) * bigger, art.peak)
            drawType(c, elev + " m", x, y + 16, 12.4 * bigger, art.peak)
          }
        }
        if !art.hidden.contains(.lettering) {
          drawType(c, "TETON RANGE", 254, 494, 23, 0x3a3831, angle: -76, tracking: 8, halo: 1.15)
          if !proof {
            drawType(
              c, "Antelope Flats", 791, 537, 16, 0x776345, angle: -12, face: "Georgia-Italic",
              tracking: 1)
          }
          if !proof {
            drawType(
              c, "Ditch Creek", 740, 762, 12, 0x315977, angle: 9, face: "Georgia-Italic",
              tracking: 0.6)
          }
          if !proof {
            drawType(c, "JACKSON HOLE", 728, 1118, 21, 0x62563f, angle: -52, tracking: 5)
          }
          for label in art.letters {
            // Avoid a partial place name at the trim, while keeping the handle of a dragged label visible.
            if proof || label == Letter.defaults.first(where: { $0.id == label.id }) {
              let angle = label.angle * .pi / 180
              let half = labelWidth(label) * 0.5 * bigger + 2
              let ht = label.size * 1.3 * bigger
              let dx = half * abs(cos(angle)) + ht * abs(sin(angle))
              let dy = half * abs(sin(angle)) + ht * abs(cos(angle))
              if !crop.insetBy(dx: dx, dy: dy).contains(label.point) { continue }
            }
            drawType(
              c, label.id, label.point.x, label.point.y, label.size * 2 * bigger, label.ink,
              angle: label.angle, face: label.face, tracking: 0.65, halo: 1.6 * art.halo)
          }
          for t in layers.towns
          where showTowns && !["Moose Wilson Road", "Moran", "Elk", "Grovont"].contains(t.name) {
            let pt = t.origin
            let span = CTLineGetTypographicBounds(
              lettering(t.name, font: "AvenirNext-DemiBold", size: 15.4 * bigger, tracking: 0), nil,
              nil, nil)
            guard crop.contains(CGRect(x: pt.x - 6, y: pt.y - 12, width: span + 18, height: 24))
            else { continue }
            c.setFillColor(cgInk(0x263839))
            c.setStrokeColor(cgInk(0xfff9e6))
            c.setLineWidth(2)
            c.addEllipse(in: CGRect(x: pt.x - 4, y: pt.y - 4, width: 8, height: 8))
            c.drawPath(using: .fillStroke)
            drawType(
              c, t.name, pt.x + 9, pt.y, 15.4 * bigger, 0x293d3d, face: "AvenirNext-DemiBold",
              left: true)
          }
        }
      }
    }.clipped()
      .accessibilityLabel(
        "Tetons map with \(Layer.allCases.count - art.hidden.count) visible layers")
  }
}
