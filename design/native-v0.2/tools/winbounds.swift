// Prints the screen bounds (x,y,w,h) of the concept's largest window, for screencapture -R.
import CoreGraphics
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as! [[String: Any]]
let ws = list.filter { ($0["kCGWindowOwnerName"] as? String) == "CartographyConcept" && ($0["kCGWindowLayer"] as? Int) == 0 }
    .map { $0["kCGWindowBounds"] as! [String: Double] }
if let b = ws.max(by: { $0["Width"]! * $0["Height"]! < $1["Width"]! * $1["Height"]! }) {
    print("\(Int(b["X"]!)),\(Int(b["Y"]!)),\(Int(b["Width"]!)),\(Int(b["Height"]!))")
}
