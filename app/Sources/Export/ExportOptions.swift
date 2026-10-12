// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreGraphics
import Foundation
import UniformTypeIdentifiers

/// The file format File › Export… writes.
enum ExportFormat: String, CaseIterable, Codable, Sendable {
    case svg, png, tiff, jpeg

    var title: String {
        switch self {
        case .svg: "SVG"
        case .png: "PNG"
        case .tiff: "GeoTIFF"
        case .jpeg: "JPEG"
        }
    }

    var fileExtension: String {
        switch self {
        case .svg: "svg"
        case .png: "png"
        case .tiff: "tif"
        case .jpeg: "jpg"
        }
    }

    var contentType: UTType {
        switch self {
        case .svg: .svg
        case .png: .png
        case .tiff: .tiff
        case .jpeg: .jpeg
        }
    }

    /// The extension of the world file the engine writes next to the image.
    var worldFileExtension: String {
        switch self {
        case .svg, .png: "pgw"
        case .tiff: "tfw"
        case .jpeg: "jgw"
        }
    }

    var isRaster: Bool { self != .svg }
}

/// Which part of the map File › Export… exports. Not remembered: the extent
/// belongs to the document, and the sheet starts at the current view.
enum ExportExtentMode: String, CaseIterable, Sendable {
    case view, all, custom

    var engine: MapExportExtentMode {
        switch self {
        case .view: .currentView
        case .all: .allLayers
        case .custom: .custom
        }
    }

    var title: String {
        switch self {
        case .view: "Current view"
        case .all: "All layers"
        case .custom: "Custom"
        }
    }
}

/// How a raster export's size is given.
enum ExportSizeMode: String, CaseIterable, Codable, Sendable {
    case pixels, page

    var title: String {
        switch self {
        case .pixels: "Pixels"
        case .page: "Page"
        }
    }
}

/// The unit the page size is shown and typed in; the engine takes millimetres.
enum PageUnit: String, CaseIterable, Codable, Sendable {
    case mm, inches

    var title: String {
        switch self {
        case .mm: "mm"
        case .inches: "in"
        }
    }

    var millimetres: Double {
        switch self {
        case .mm: 1
        case .inches: 25.4
        }
    }
}

/// Paper sizes of the page mode, portrait, in millimetres.
enum PaperPreset: String, CaseIterable, Codable, Sendable {
    case a4, a3, a2, a1, letter, tabloid, custom

    var title: String {
        switch self {
        case .a4: "A4"
        case .a3: "A3"
        case .a2: "A2"
        case .a1: "A1"
        case .letter: "Letter"
        case .tabloid: "Tabloid"
        case .custom: "Custom"
        }
    }

    /// Width and height in millimetres, portrait; `nil` for `custom`.
    var portraitMillimetres: (width: Double, height: Double)? {
        switch self {
        case .a4: (210, 297)
        case .a3: (297, 420)
        case .a2: (420, 594)
        case .a1: (594, 841)
        case .letter: (215.9, 279.4)
        case .tabloid: (279.4, 431.8)
        case .custom: nil
        }
    }
}

enum PageOrientation: String, CaseIterable, Codable, Sendable {
    case portrait, landscape

    var title: String {
        switch self {
        case .portrait: "Portrait"
        case .landscape: "Landscape"
        }
    }
}

enum ExportBackground: String, CaseIterable, Codable, Sendable {
    case white, transparent

    var title: String {
        switch self {
        case .white: "White"
        case .transparent: "Transparent"
        }
    }
}

enum ExportCompression: String, CaseIterable, Codable, Sendable {
    case none, lzw, deflate

    var title: String {
        switch self {
        case .none: "None"
        case .lzw: "LZW"
        case .deflate: "Deflate"
        }
    }

    var engine: TiffCompression {
        switch self {
        case .none: .none
        case .lzw: .lzw
        case .deflate: .deflate
        }
    }
}

enum ExportSvgUnit: String, CaseIterable, Codable, Sendable {
    case px, pt, mm

    var engine: SvgUnit {
        switch self {
        case .px: .px
        case .pt: .pt
        case .mm: .mm
        }
    }
}

/// The choices of the export sheet, and the pure conversions between them
/// and what the engine takes. One value per format is remembered in
/// `UserDefaults` (a per-user convenience, not part of the project).
struct ExportOptions: Codable, Equatable, Sendable {
    /// The resolutions offered in the sheet; any positive value is valid.
    static let dpiPresets: [Double] = [72, 144, 150, 300, 600]
    /// Invalid draft values stay visible in the text field, but never become
    /// picker tags. Formatting valid large values must not convert to Int.
    static func dpiChoices(including dpi: Double) -> [Double] {
        guard dpi.isFinite, dpi > 0, !dpiPresets.contains(dpi) else { return dpiPresets }
        return (dpiPresets + [dpi]).sorted()
    }

    static func dpiLabel(_ dpi: Double) -> String {
        String(format: "%.6g dpi", dpi)
    }

    /// The bits per sample a GeoTIFF can have; the other rasters have 8.
    static let tiffBits = [8, 16]
    /// The JPEG quality range the engine accepts.
    static let qualityRange = 1...100
    /// The largest JPEG side, a limit of the format.
    static let jpegMaxSide = 65_535
    /// The SVG coordinate precision range the engine accepts.
    static let precisionRange = 0...6

    var format: ExportFormat

    // Raster
    var sizeMode: ExportSizeMode = .pixels
    var pixelWidth = 1800
    var pixelHeight = 1200
    var paper: PaperPreset = .a4
    var orientation: PageOrientation = .portrait
    /// The custom page, portrait or not as typed, in millimetres; presets
    /// ignore it.
    var customWidthMm = 210.0
    var customHeightMm = 297.0
    var pageUnit: PageUnit = .mm
    var dpi = 144.0
    var background: ExportBackground = .white
    var worldFile = false
    var compression: ExportCompression = .lzw
    /// Bits per sample of a GeoTIFF, 8 or 16.
    var bits = 8
    var jpegQuality = 85

    // SVG
    /// Terrain requires a physical page; other maps opt in explicitly.
    var svgPhysicalPage = false
    var svgUnit: ExportSvgUnit = .px
    var svgPrecision = 2
    var illustrator = true
    var linkImages = false
    var outlineText = false

    /// The defaults for `format` on a canvas of `canvasSize` points: the
    /// canvas at twice its size, 144 dpi, so a pixel export looks like the
    /// canvas on a Retina screen.
    static func defaults(for format: ExportFormat, canvasSize: CGSize) -> ExportOptions {
        var options = ExportOptions(format: format)
        options.pixelWidth = max(1, Int((canvasSize.width * 2).rounded()))
        options.pixelHeight = max(1, Int((canvasSize.height * 2).rounded()))
        options.dpi = 144
        return options
    }

    // MARK: - Page and pixels

    /// The page in millimetres, the orientation applied to a preset.
    var pageMillimetres: (width: Double, height: Double) {
        guard let size = paper.portraitMillimetres else { return (customWidthMm, customHeightMm) }
        switch orientation {
        case .portrait: return size
        case .landscape: return (size.height, size.width)
        }
    }

    /// A length in millimetres in `pageUnit`, for the page fields.
    func display(_ millimetres: Double) -> Double {
        millimetres / pageUnit.millimetres
    }

    /// A length typed in `pageUnit`, in millimetres.
    func millimetres(_ display: Double) -> Double {
        display * pageUnit.millimetres
    }

    /// Pixels of a page length at `dpi`, rounded as the engine rounds them.
    static func pixels(millimetres: Double, dpi: Double) -> Int {
        let px = (millimetres / 25.4 * dpi).rounded()
        guard px.isFinite, px >= 0, px <= Double(UInt32.max) else { return 0 }
        return Int(px)
    }

    /// The image size the export will have, as the sheet announces it.
    var pixelSize: (width: Int, height: Int) {
        switch sizeMode {
        case .pixels:
            return (pixelWidth, pixelHeight)
        case .page:
            let page = pageMillimetres
            return (Self.pixels(millimetres: page.width, dpi: dpi), Self.pixels(millimetres: page.height, dpi: dpi))
        }
    }

    /// Why the options cannot be exported, or `nil` when they can. The
    /// engine checks them again.
    var problem: String? {
        if format.isRaster || svgPhysicalPage {
            guard dpi.isFinite, dpi > 0 else { return "The resolution must be more than 0 dpi." }
            let size = pixelSize
            guard size.width >= 1, size.height >= 1 else { return "The image must be at least 1 × 1 pixels." }
            guard size.width <= Int(UInt32.max), size.height <= Int(UInt32.max) else {
                return "The image is too large."
            }
            if format == .tiff, !Self.tiffBits.contains(bits) {
                return "A GeoTIFF has 8 or 16 bits a sample."
            }
            if format == .jpeg {
                guard Self.qualityRange.contains(jpegQuality) else { return "The quality must be 1 to 100." }
                guard size.width <= Self.jpegMaxSide, size.height <= Self.jpegMaxSide else {
                    return "A JPEG is at most \(Self.jpegMaxSide) pixels a side; export PNG or GeoTIFF."
                }
            }
        }
        if format == .svg {
            guard Self.precisionRange.contains(svgPrecision) else { return "The precision must be 0 to 6." }
        }
        return nil
    }

    // MARK: - Engine options

    /// Shared raster/physical-SVG layout. Rust resolves the page and exact
    /// independent X/Y lattice; Swift only converts units entered in controls.
    var engineSize: ExportSize {
        switch sizeMode {
        case .pixels:
            .pixels(width: UInt32(clamping: pixelWidth), height: UInt32(clamping: pixelHeight), dpi: dpi)
        case .page:
            .page(widthMm: pageMillimetres.width, heightMm: pageMillimetres.height, dpi: dpi)
        }
    }

    mutating func requirePhysicalSvg(canvasSize: CGSize) {
        guard format == .svg, !svgPhysicalPage else { return }
        svgPhysicalPage = true
        sizeMode = .page
        paper = .custom
        customWidthMm = max(1, canvasSize.width) * 25.4 / 72
        customHeightMm = max(1, canvasSize.height) * 25.4 / 72
    }

    /// The options of `Engine.prepareRasterExport` for `extent`, or the
    /// current view when `nil`.
    func rasterExportOptions(extent: ViewExtent?) -> RasterExportOptions {
        let size = engineSize
        let rasterFormat: RasterFormat = switch format {
        case .tiff: .tiff(compression: compression.engine)
        case .jpeg: .jpeg(quality: UInt8(clamping: jpegQuality))
        case .png, .svg: .png
        }
        return RasterExportOptions(
            format: rasterFormat,
            size: size,
            bits: format == .tiff ? UInt8(clamping: bits) : 8,
            background: isOpaque ? StyleColor(r: 255, g: 255, b: 255, a: 255) : nil,
            worldFile: writesWorldFile,
            extent: extent)
    }

    /// Whether the image is drawn on white: always for a JPEG, which has
    /// no alpha channel.
    var isOpaque: Bool { background == .white || format == .jpeg }

    /// Whether a world file and `.prj` are written: always for a JPEG,
    /// which holds no georeferencing of its own.
    var writesWorldFile: Bool { worldFile || format == .jpeg }

    /// The options of `Engine.exportSvg` for `extent`, or the current view
    /// when `nil`.
    func svgExportOptions(extent: ViewExtent?) -> SvgExportOptions {
        SvgExportOptions(
            precision: UInt8(clamping: svgPrecision),
            unit: svgUnit.engine,
            illustrator: illustrator,
            linkImages: linkImages,
            outlineText: outlineText,
            extent: extent)
    }

    /// Why `extent` cannot be exported, or `nil` when it can: four finite
    /// numbers, each maximum above its minimum, as `carto export --extent`
    /// takes them. The engine grows it to the page's aspect.
    static func problem(of extent: ViewExtent) -> String? {
        let values = [extent.minX, extent.minY, extent.maxX, extent.maxY]
        guard values.allSatisfy(\.isFinite) else { return "The extent must be four numbers." }
        guard extent.maxX > extent.minX, extent.maxY > extent.minY else {
            return "Each maximum of the extent must be larger than its minimum."
        }
        return nil
    }

    /// Map units per page unit (pixel or point) when `extent` is drawn on a
    /// `width` × `height` page: the extent grown to the page's aspect, as
    /// the engine grows it. `nil` for an empty page or extent.
    static func unitsPerPageUnit(extent: ViewExtent, width: Int, height: Int) -> Double? {
        guard width > 0, height > 0, problem(of: extent) == nil else { return nil }
        let fitted = fitViewExtent(extent: extent, width: Double(width), height: Double(height))
        return (fitted.maxX - fitted.minX) / Double(width)
    }

    /// An SVG document as Copy as SVG puts it on the pasteboard: without
    /// the XML declaration the engine writes for files, so pasted text
    /// starts at `<svg` (UTF-8, the declaration's only content, is the
    /// default anyway).
    static func pasteboardSvg(_ svg: String) -> String {
        guard svg.hasPrefix("<?xml"), let end = svg.range(of: "?>") else { return svg }
        return String(svg[end.upperBound...].drop { $0.isWhitespace })
    }

    // MARK: - Remembered choices

    private static func key(_ format: ExportFormat) -> String { "ExportOptions.\(format.rawValue)" }
    private static let lastFormatKey = "ExportOptions.lastFormat"

    /// The options last used for `format`, or its defaults.
    static func remembered(for format: ExportFormat, canvasSize: CGSize,
                           in defaults: UserDefaults = .standard) -> ExportOptions {
        guard let data = defaults.data(forKey: key(format)),
              var options = try? JSONDecoder().decode(ExportOptions.self, from: data)
        else { return Self.defaults(for: format, canvasSize: canvasSize) }
        options.format = format
        return options
    }

    /// The format last exported, or PNG.
    static func lastFormat(in defaults: UserDefaults = .standard) -> ExportFormat {
        defaults.string(forKey: lastFormatKey).flatMap(ExportFormat.init(rawValue:)) ?? .png
    }

    /// Remember these options for their format, and the format as the last one.
    func remember(in defaults: UserDefaults = .standard) {
        if let data = try? JSONEncoder().encode(self) {
            defaults.set(data, forKey: Self.key(format))
        }
        defaults.set(format.rawValue, forKey: Self.lastFormatKey)
    }
}

extension ExportOptions {
    /// Older remembered options decode with the defaults for fields they
    /// lack, so adding a choice never forgets the others.
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.init(format: try c.decode(ExportFormat.self, forKey: .format))
        sizeMode = try c.decodeIfPresent(ExportSizeMode.self, forKey: .sizeMode) ?? sizeMode
        pixelWidth = try c.decodeIfPresent(Int.self, forKey: .pixelWidth) ?? pixelWidth
        pixelHeight = try c.decodeIfPresent(Int.self, forKey: .pixelHeight) ?? pixelHeight
        paper = try c.decodeIfPresent(PaperPreset.self, forKey: .paper) ?? paper
        orientation = try c.decodeIfPresent(PageOrientation.self, forKey: .orientation) ?? orientation
        customWidthMm = try c.decodeIfPresent(Double.self, forKey: .customWidthMm) ?? customWidthMm
        customHeightMm = try c.decodeIfPresent(Double.self, forKey: .customHeightMm) ?? customHeightMm
        pageUnit = try c.decodeIfPresent(PageUnit.self, forKey: .pageUnit) ?? pageUnit
        dpi = try c.decodeIfPresent(Double.self, forKey: .dpi) ?? dpi
        background = try c.decodeIfPresent(ExportBackground.self, forKey: .background) ?? background
        worldFile = try c.decodeIfPresent(Bool.self, forKey: .worldFile) ?? worldFile
        compression = try c.decodeIfPresent(ExportCompression.self, forKey: .compression) ?? compression
        bits = try c.decodeIfPresent(Int.self, forKey: .bits) ?? bits
        jpegQuality = try c.decodeIfPresent(Int.self, forKey: .jpegQuality) ?? jpegQuality
        svgPhysicalPage = try c.decodeIfPresent(Bool.self, forKey: .svgPhysicalPage) ?? svgPhysicalPage
        svgUnit = try c.decodeIfPresent(ExportSvgUnit.self, forKey: .svgUnit) ?? svgUnit
        svgPrecision = try c.decodeIfPresent(Int.self, forKey: .svgPrecision) ?? svgPrecision
        illustrator = try c.decodeIfPresent(Bool.self, forKey: .illustrator) ?? illustrator
        linkImages = try c.decodeIfPresent(Bool.self, forKey: .linkImages) ?? linkImages
        outlineText = try c.decodeIfPresent(Bool.self, forKey: .outlineText) ?? outlineText
    }
}
