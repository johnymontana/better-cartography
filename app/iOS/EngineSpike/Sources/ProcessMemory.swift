// Better Cartography — proprietary, see app/LICENSE.
@preconcurrency import Darwin
import Foundation

/// The process's memory as the system accounts it (`phys_footprint`, what
/// the iOS memory limit is measured against), now and at its highest so far.
/// In the simulator the process is a process of the Mac: the numbers are the
/// Mac's accounting of it, not a device's.
enum ProcessMemory {
    struct Reading: Sendable {
        var footprintBytes: UInt64
        var peakBytes: UInt64

        var text: String {
            String(format: "footprint-mb=%.0f peak-footprint-mb=%.0f",
                   Double(footprintBytes) / 1_048_576, Double(peakBytes) / 1_048_576)
        }
    }

    static func read() -> Reading? {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<integer_t>.size)
        let status = withUnsafeMutablePointer(to: &info) { pointer in
            pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { words in
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), words, &count)
            }
        }
        guard status == KERN_SUCCESS else { return nil }
        return Reading(footprintBytes: info.phys_footprint,
                       peakBytes: UInt64(max(0, info.ledger_phys_footprint_peak)))
    }
}
