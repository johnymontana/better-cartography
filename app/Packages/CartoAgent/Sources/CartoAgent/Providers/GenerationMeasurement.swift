// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// One actual SessionRunner stream, including streams interrupted by a tool
/// boundary. No prompt, response, tool argument or reasoning text is retained.
public struct GenerationMeasurement: Codable, Sendable, Equatable {
    /// The provider stream's terminal state, distinct from the agent task's state.
    /// A normal runner tool boundary can end the stream with `failed`.
    public enum Terminal: String, Codable, Sendable { case completed, cancelled, failed }

    public let generationID: GenerationHandle.ID
    public let terminal: Terminal
    /// Generated text/structured content, not the UI acknowledgment or first tool
    /// call. Nil when a stream produces tools without visible generated content.
    public let firstVisibleOutputMilliseconds: Double?
    public let totalMilliseconds: Double
    public let snapshotCount: Int
    /// The latest nonempty usage actually reported by an SDK snapshot. On an
    /// interrupted stream this is partial, never an estimate of the missing tail.
    /// SDK-internal continuations and missing token counts remain unknown.
    public let lastSDKUsage: GenerationUsage?
    /// Actual executor inputs, including internal SDK continuations. An admitted
    /// prepared input proves budget fit only, never goal completion.
    public let actualRequests: [RequestBudgetMeasurement]

    private enum CodingKeys: String, CodingKey {
        case generationID = "generation_id"
        case terminal
        case firstVisibleOutputMilliseconds = "first_visible_output_ms"
        case totalMilliseconds = "total_ms"
        case snapshotCount = "snapshot_count"
        case lastSDKUsage = "last_sdk_usage"
        case actualRequests = "actual_requests"
    }

    public func encode(to encoder: any Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(generationID, forKey: .generationID)
        try values.encode(terminal, forKey: .terminal)
        try values.encode(firstVisibleOutputMilliseconds, forKey: .firstVisibleOutputMilliseconds)
        try values.encode(totalMilliseconds, forKey: .totalMilliseconds)
        try values.encode(snapshotCount, forKey: .snapshotCount)
        try values.encode(lastSDKUsage, forKey: .lastSDKUsage)
        try values.encode(actualRequests, forKey: .actualRequests)
    }

    public init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        generationID = try values.decode(GenerationHandle.ID.self, forKey: .generationID)
        terminal = try values.decode(Terminal.self, forKey: .terminal)
        firstVisibleOutputMilliseconds = try values.decodeIfPresent(Double.self, forKey: .firstVisibleOutputMilliseconds)
        totalMilliseconds = try values.decode(Double.self, forKey: .totalMilliseconds)
        snapshotCount = try values.decode(Int.self, forKey: .snapshotCount)
        lastSDKUsage = try values.decodeIfPresent(GenerationUsage.self, forKey: .lastSDKUsage)
        actualRequests = try values.decodeIfPresent([RequestBudgetMeasurement].self, forKey: .actualRequests) ?? []
    }

    init(generationID: GenerationHandle.ID, terminal: Terminal,
         firstVisibleOutput: Duration?, total: Duration, snapshotCount: Int,
         lastSDKUsage: GenerationUsage?, actualRequests: [RequestBudgetMeasurement] = []) {
        self.generationID = generationID
        self.terminal = terminal
        self.firstVisibleOutputMilliseconds = firstVisibleOutput?.milliseconds
        self.totalMilliseconds = total.milliseconds
        self.snapshotCount = snapshotCount
        self.lastSDKUsage = lastSDKUsage
        self.actualRequests = actualRequests
    }
}
