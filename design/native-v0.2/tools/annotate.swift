// Renders annotated design boards from concept screenshots.
// Usage: swift tools/annotate.swift boards.json <capture-dir> <out-dir>
// Callout coordinates are in window points (screenshots are captured at 2x).
import AppKit

struct Callout: Decodable { let x: Double; let y: Double; let label: String; let text: String }
struct Board: Decodable {
    let image: String
    let out: String
    let title: String
    let subtitle: String
    let callouts: [Callout]
}

let args = CommandLine.arguments
let boards = try JSONDecoder().decode([Board].self, from: Data(contentsOf: URL(fileURLWithPath: args[1])))
let captures = URL(fileURLWithPath: args[2])
let outDir = URL(fileURLWithPath: args[3])

let accent = NSColor(srgbRed: 0.85, green: 0.20, blue: 0.45, alpha: 1)
let ink = NSColor(srgbRed: 0.12, green: 0.13, blue: 0.14, alpha: 1)

for b in boards {
    guard let shot = NSImage(contentsOf: captures.appendingPathComponent(b.image)),
          let rep = shot.representations.first else { fatalError("missing \(b.image)") }
    let iw = Double(rep.pixelsWide), ih = Double(rep.pixelsHigh)
    let panel = 1040.0, header = 200.0, pad = 60.0
    let W = iw + panel + pad * 3, H = max(ih + header + pad * 2, header + pad + 140 * Double(b.callouts.count) + 200)

    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(W), pixelsHigh: Int(H), bitsPerSample: 8,
                                  samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                                  bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    let cg = NSGraphicsContext(bitmapImageRep: bitmap)!.cgContext
    cg.translateBy(x: 0, y: H); cg.scaleBy(x: 1, y: -1)
    NSGraphicsContext.current = NSGraphicsContext(cgContext: cg, flipped: true)

    NSColor(srgbRed: 0.965, green: 0.958, blue: 0.94, alpha: 1).setFill()
    NSRect(x: 0, y: 0, width: W, height: H).fill()

    func draw(_ s: String, _ r: NSRect, size: Double, weight: NSFont.Weight = .regular, color: NSColor = ink) {
        let para = NSMutableParagraphStyle(); para.lineBreakMode = .byWordWrapping
        NSAttributedString(string: s, attributes: [.font: NSFont.systemFont(ofSize: size, weight: weight),
                                                   .foregroundColor: color, .paragraphStyle: para])
            .draw(with: r, options: [.usesLineFragmentOrigin], context: nil)
    }
    func height(_ s: String, width: Double, size: Double) -> Double {
        NSAttributedString(string: s, attributes: [.font: NSFont.systemFont(ofSize: size)])
            .boundingRect(with: NSSize(width: width, height: 10_000), options: [.usesLineFragmentOrigin]).height
    }

    draw(b.title, NSRect(x: pad, y: 50, width: W - pad * 2, height: 80), size: 54, weight: .bold)
    draw(b.subtitle, NSRect(x: pad, y: 122, width: W - pad * 2, height: 60), size: 28, color: .secondaryLabelColor)

    // Screenshot with a soft frame. Drawn in a flipped context, so flip the image back.
    let imgRect = NSRect(x: pad, y: header, width: iw, height: ih)
    NSGraphicsContext.saveGraphicsState()
    let shadow = NSShadow(); shadow.shadowBlurRadius = 30; shadow.shadowColor = NSColor.black.withAlphaComponent(0.25)
    shadow.set()
    NSColor.white.setFill(); NSBezierPath(roundedRect: imgRect, xRadius: 24, yRadius: 24).fill()
    NSGraphicsContext.restoreGraphicsState()
    NSGraphicsContext.saveGraphicsState()
    NSBezierPath(roundedRect: imgRect, xRadius: 24, yRadius: 24).addClip()
    shot.draw(in: imgRect, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
    NSGraphicsContext.restoreGraphicsState()

    func marker(_ n: Int, at p: NSPoint, r: Double = 24) {
        let disc = NSRect(x: p.x - r, y: p.y - r, width: r * 2, height: r * 2)
        NSGraphicsContext.saveGraphicsState()
        let sh = NSShadow(); sh.shadowBlurRadius = 8; sh.shadowColor = NSColor.black.withAlphaComponent(0.35); sh.set()
        accent.setFill(); NSBezierPath(ovalIn: disc).fill()
        NSGraphicsContext.restoreGraphicsState()
        NSColor.white.setStroke(); let ring = NSBezierPath(ovalIn: disc); ring.lineWidth = 5; ring.stroke()
        let t = "\(n)" as NSString
        let attrs: [NSAttributedString.Key: Any] = [.font: NSFont.systemFont(ofSize: r * 1.05, weight: .bold), .foregroundColor: NSColor.white]
        let sz = t.size(withAttributes: attrs)
        t.draw(at: NSPoint(x: p.x - sz.width / 2, y: p.y - sz.height / 2), withAttributes: attrs)
    }

    for (i, c) in b.callouts.enumerated() {
        marker(i + 1, at: NSPoint(x: pad + c.x * 2, y: header + c.y * 2))
    }

    // Legend panel.
    let lx = pad * 2 + iw
    var y = header + 10
    for (i, c) in b.callouts.enumerated() {
        marker(i + 1, at: NSPoint(x: lx + 30, y: y + 26), r: 26)
        draw(c.label, NSRect(x: lx + 76, y: y + 2, width: panel - 80, height: 50), size: 30, weight: .semibold)
        let th = height(c.text, width: panel - 80, size: 25)
        draw(c.text, NSRect(x: lx + 76, y: y + 46, width: panel - 80, height: th + 10), size: 25, color: NSColor(white: 0.32, alpha: 1))
        y += 64 + th + 30
    }
    draw("Better Cartography · native concept v0.2 · design/native-v0.2 · fictional data",
         NSRect(x: pad, y: H - 70, width: W - pad * 2, height: 40), size: 22, color: .tertiaryLabelColor)

    NSGraphicsContext.restoreGraphicsState()
    let png = bitmap.representation(using: .png, properties: [:])!
    try png.write(to: outDir.appendingPathComponent(b.out))
    print("wrote", b.out)
}
