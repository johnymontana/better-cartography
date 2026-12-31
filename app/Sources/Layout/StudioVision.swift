// Better Cartography — proprietary, see app/LICENSE.
import CoreImage

/// Whole-sheet screen aids, downstream of ICC and plate compositing.
/// The input and output are both encoded sRGB. No export is involved.
enum StudioVision: String, CaseIterable {
    case normal = "Standard"
    case gray = "Grayscale"
    case contrast = "Reduced contrast"
    case protan = "Protanopia"
    case deutan = "Deuteranopia"
    case tritan = "Tritanopia"

    var explanation: String {
        switch self {
        case .normal: "Screen preview only. The document colors and export instructions stay unchanged."
        case .gray: "Relative luminance of the preview in linear sRGB. No ink conversion."
        case .contrast: "Preview at 70% contrast. A visual check only, without a pass or fail rating."
        case .protan, .deutan, .tritan:
            "Approximate color vision simulation on the preview only. Individual perception varies."
        }
    }

    func apply(to source: CIImage) -> CIImage {
        switch self {
        case .normal: return source
        case .contrast: return source.applyingFilter("CIColorControls", parameters: [kCIInputContrastKey: 0.7])
        default: break
        }
        func row(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat) -> CIVector {
            CIVector(x: r, y: g, z: b, w: 0)
        }
        // Machado, Oliveira & Fernandes (2009), severity 1.0, linear RGB.
        // Reference coefficients https://github.com/njsmith/colorspacious/blob/master/colorspacious/cvd.py
        let rgb: (CIVector, CIVector, CIVector)
        switch self {
        case .protan:
            rgb = (row(0.152286, 1.052583, -0.204868), row(0.114503, 0.786281, 0.099216),
                   row(-0.003882, -0.048116, 1.051998))
        case .deutan:
            rgb = (row(0.367322, 0.860646, -0.227968), row(0.280085, 0.672501, 0.047413),
                   row(-0.011820, 0.042940, 0.968881))
        case .tritan:
            rgb = (row(1.255528, -0.076749, -0.178779), row(-0.078411, 0.930809, 0.147602),
                   row(0.004733, 0.691367, 0.303900))
        default:
            let luma = row(0.2126, 0.7152, 0.0722)
            rgb = (luma, luma, luma)
        }
        return source.applyingFilter("CISRGBToneCurveToLinear")
            .applyingFilter("CIColorMatrix", parameters: [
                "inputRVector": rgb.0, "inputGVector": rgb.1, "inputBVector": rgb.2
            ])
            .applyingFilter("CIColorClamp")
            .applyingFilter("CILinearToSRGBToneCurve")
    }
}
