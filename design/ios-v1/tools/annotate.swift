// Adapted from native-v0.2. Work in source pixels until the final board layout.
// Simulator screenshots include the entire display at the device's own scale.
import AppKit
import CoreImage

struct Panel: Decodable {
    let path: String
    let runtime: String
    let model: String
    let width: Int?
}

struct Board: Decodable {
    let key: String
    let title: String
    let callout: String
    let panels: [Panel]
}

let args = CommandLine.arguments
let boards = try JSONDecoder().decode([Board].self, from: Data(contentsOf: URL(fileURLWithPath: args[1])))
let destination = URL(fileURLWithPath: args[2])
let reader = args[3] == "reader"
let ink = NSColor(srgbRed: 0.08, green: 0.18, blue: 0.22, alpha: 1)
let teal = NSColor(srgbRed: 0.03, green: 0.40, blue: 0.40, alpha: 1)
let paper = NSColor(srgbRed: 0.96, green: 0.96, blue: 0.94, alpha: 1)

func text(_ string: String, _ x: Double, _ y: Double, _ size: Double,
          _ weight: NSFont.Weight = .regular, _ color: NSColor = ink) {
    let line = NSAttributedString(string: string, attributes: [
        .font: NSFont.systemFont(ofSize: size, weight: weight), .foregroundColor: color
    ])
    line.draw(at: NSPoint(x: x, y: y))
}

func render(_ url: URL, _ w: Double, _ h: Double, _ draw: () throws -> Void) throws {
    guard let image = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(w), pixelsHigh: Int(h),
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0),
        let context = NSGraphicsContext(bitmapImageRep: image)?.cgContext else {
        throw CocoaError(.fileWriteUnknown)
    }
    NSGraphicsContext.saveGraphicsState()
    defer { NSGraphicsContext.restoreGraphicsState() }
    context.translateBy(x: 0, y: h)
    context.scaleBy(x: 1, y: -1)
    NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: true)
    NSGraphicsContext.current?.imageInterpolation = .high
    paper.setFill()
    NSRect(x: 0, y: 0, width: w, height: h).fill()
    try draw()
    guard let data = image.representation(using: .jpeg, properties: [.compressionFactor: 0.93]) else {
        throw CocoaError(.fileWriteUnknown)
    }
    try data.write(to: url, options: .atomic)
}

let renderer = CIContext(options: [.cacheIntermediates: false])

func panel(_ p: Panel) throws -> CGImage {
    guard let shot = NSBitmapImageRep(data: try Data(contentsOf: URL(fileURLWithPath: p.path)))?.cgImage else {
        throw CocoaError(.fileReadCorruptFile)
    }
    guard let width = p.width else { return shot }
    // The authoring concept centers a real point-sized viewport on a 2x iPad.
    // simctl can return the portrait framebuffer for a landscape-right scene.
    let upright: CGImage
    if shot.width < shot.height {
        let landscape = CIImage(cgImage: shot).oriented(.left)
        guard let rotated = renderer.createCGImage(landscape, from: landscape.extent) else {
            throw CocoaError(.fileReadCorruptFile)
        }
        upright = rotated
    } else {
        upright = shot
    }
    let pixels = width * 2
    guard upright.width >= pixels,
        let crop = upright.cropping(to: CGRect(x: (upright.width - pixels) / 2, y: 0,
                                            width: pixels, height: upright.height)) else {
        throw CocoaError(.validationNumberTooSmall, userInfo: [NSLocalizedDescriptionKey:
            "Capture authoring on a landscape 13-inch iPad, at least 1366 pt wide."])
    }
    return crop
}

func image(_ shot: CGImage, at rect: NSRect) {
    NSImage(cgImage: shot, size: rect.size).draw(in: rect, from: .zero, operation: .copy,
                                                fraction: 1, respectFlipped: true, hints: nil)
}

func board(_ b: Board) throws {
    let panels = try b.panels.map(panel)
    let height = reader ? 1376.0 : 1032.0
    let widths = panels.map { (Double($0.width) / Double($0.height) * height).rounded() }
    let pad = 38.0
    let width = widths.reduce(pad) { $0 + $1 + pad }
    let file = destination.appendingPathComponent(b.key + ".jpg")
    try render(file, width, height + 245) {
        text("BETTER CARTOGRAPHY    /    " + b.key.uppercased(), pad, 24, 19, .bold, teal)
        text(b.title, pad, 53, 43, .bold)
        text(b.callout, pad, 111, 23, .medium)
        var x = pad
        for (i, p) in b.panels.enumerated() {
            let device = p.width.map { "\($0) pt" } ?? p.model.replacingOccurrences(of: "-", with: " ")
            text(device + "   ·   " + p.runtime, x, 164, 21, .semibold, teal)
            image(panels[i], at: NSRect(x: x, y: 201, width: widths[i], height: height))
            x += widths[i] + pad
        }
    }
}

for value in boards {
    try autoreleasepool { try board(value) }
}
let columns = reader ? 3 : 2
let rows = (boards.count + columns - 1) / columns
let tileW = reader ? 610.0 : 1080.0
let tileH = reader ? 648.0 : 422.0
let contact = destination.appendingPathComponent(args[3] + "-contact.jpg")
try render(contact, 30 + tileW * Double(columns), 132 + tileH * Double(rows)) {
    text("Better Cartography    /    " + (reader ? "Reader" : "iPad authoring"), 35, 24, 38, .bold)
    let devices = reader ? "iPhone and iPad" : "375, 678, 1024 and 1366 pt"
    text("Scripted concept    ·    " + devices + "    ·    simulator only", 35, 77, 23, .medium, teal)
    for (i, b) in boards.enumerated() {
        try autoreleasepool {
            let path = destination.appendingPathComponent(b.key + ".jpg")
            guard let shot = NSBitmapImageRep(data: try Data(contentsOf: path))?.cgImage else {
                throw CocoaError(.fileReadCorruptFile)
            }
            let x = 30 + Double(i % columns) * tileW
            let y = 135 + Double(i / columns) * tileH
            text(b.key, x + 13, y, 23, .bold, teal)
            let scale = min((tileW - 24) / Double(shot.width), (tileH - 50) / Double(shot.height))
            image(shot, at: NSRect(x: x, y: y + 30, width: scale * Double(shot.width),
                                  height: scale * Double(shot.height)))
        }
    }
}
