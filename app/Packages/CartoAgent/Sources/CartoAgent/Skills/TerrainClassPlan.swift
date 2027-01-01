// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A preset for the native class editor. Never interpret pasted class limits
/// or turn a terrain styling request into physical analysis.
public enum TerrainClassPlan: Sendable, Equatable {
    case aspect, slope

    public init?(_ text: String) {
        let start = #"^(?:show|map|derive|generate|make|create|classify|calculate|find) (?:me )?(?:the |this |these )?"#
        let end = #"(?: in degrees)?(?: (?:on|for|from) (?:this|the|my|selected) (?:terrain|dem|elevation layer))?[.!?]?$"#
        let direction = #"(?:aspect(?: classes| polygons| ranges)?|slope aspect|which slopes face north|north[- ]facing slopes)(?: and distinguish flat ground from missing elevation)?"#
        let gradient = #"(?:slope(?: classes| polygons| ranges| steepness)?|steepest hillsides|slopes by steepness)"#
        if text.range(of: start + direction + end, options: .regularExpression) != nil { self = .aspect }
        else if text.range(of: start + gradient + end, options: .regularExpression) != nil { self = .slope }
        else { return nil }
    }

    public var boundaries: String {
        self == .aspect ? "22.5, 67.5, 112.5, 157.5, 202.5, 247.5, 292.5, 337.5" : "0, 5, 15, 30, 45, 90"
    }
    public var title: String { self == .aspect ? "Downhill aspect" : "Slope in degrees" }
    public var explanation: String {
        self == .aspect
            ? "Eight directions clockwise from grid north. North wraps from 337.5° to below 22.5°. Flat ground has its own sample."
            : "Five steepness classes darken from level to steep. Breaks include their lower bound. The last class includes 90°."
    }
}
