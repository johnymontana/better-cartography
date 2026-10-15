// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

@Suite struct HeadlessMetadataTests {
    @Test func actualHardwareAndExplicitMockCannotBecomeSixteenGBQualification() throws {
        let config = try HeadlessConfiguration.decode(Data(#"{"schema_version":1,"provider":"mock","resource_profile":"memory-16gb","script":[]}"#.utf8))
        let profile = ModelProfile(id: "headless-mock", name: "Test script", text: ModelReference(kind: .mlx, repo: "headless/mock"), vision: nil)
        let metadata = try HeadlessMetadata.make(configuration: config, profile: profile, actualModels: [],
                                                  limits: .object([:]), executable: nil, catalog: ModelCatalog.shipped())
        #expect(metadata["qualification"] == .string("mock-only"))
        #expect(metadata["sixteen_gb_reference_qualified"] == .bool(false))
        #expect(metadata["hardware"]?["physical_memory_bytes"] == .integer(Int64(clamping: ProcessInfo.processInfo.physicalMemory)))
        #expect(metadata["resource_policy"]?["id"] == .string("memory-16gb"))
        #expect(metadata["actual_models"] == .array([]))
    }

    @Test func executableHashTracksActualSameLengthByteChanges() throws {
        let directory = try TemporaryDirectory(), file = directory.url.appending(path: "runner")
        try Data("abc".utf8).write(to: file)
        #expect(try HeadlessMetadata.sha256(file) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        try Data("abd".utf8).write(to: file)
        #expect(try HeadlessMetadata.sha256(file) != "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    }
}
