import Foundation
import XCTest
@testable import Arca9SwiftUI
import Arca9TestSupport

final class F1ConformanceVectorRunnerTests: XCTestCase {
    /// The frozen F1 pin. The test reads it and never writes it.
    private struct ConnectorDigestPinFile: Decodable {
        let format_version: Int
        let digests: [ArcaConnectorVectorDigest]
    }

    private static func repoRootURL() -> URL {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 {
            url.deleteLastPathComponent()
        }
        return url
    }

    func testF1SwiftUIConnectorDrivesAll29ConformanceVectorsWithIdenticalDigests() throws {
        let bundle = try ArcaConformanceVectorBundle.load(fromRepoRoot: Self.repoRootURL())
        let digests = try ArcaConformanceRunner.runConnectorConformanceSuite(bundle: bundle)
        XCTAssertEqual(digests.count, 29)

        let pinURL = Self.repoRootURL()
            .appendingPathComponent("tests", isDirectory: true)
            .appendingPathComponent("conformance", isDirectory: true)
            .appendingPathComponent("vectors", isDirectory: true)
            .appendingPathComponent("connector-digests-v1.json")
        let pin = try JSONDecoder().decode(ConnectorDigestPinFile.self, from: Data(contentsOf: pinURL))
        XCTAssertEqual(pin.format_version, 1)
        XCTAssertEqual(pin.digests.count, 29)
        XCTAssertEqual(digests, pin.digests, "SwiftUI digests must equal the frozen pin by value")

        let textCount = digests.filter { $0.kind == "text-v1" }.count
        let repCount = digests.filter { $0.kind == "replication-v1" }.count
        let binCount = digests.filter { $0.kind.hasPrefix("binary-v1-") }.count
        XCTAssertEqual(textCount, 9)
        XCTAssertEqual(repCount, 5)
        XCTAssertEqual(binCount, 15)
        XCTAssertEqual(
            digests.filter { $0.kind == "binary-v1-snapshot" }.map(\.id),
            ["empty-runtime", "populated-authoring"]
        )
        XCTAssertEqual(Set(digests.map(\.id)).count, digests.count)

        if ProcessInfo.processInfo.environment["ARCANINE_PRINT_CONNECTOR_DIGESTS"] != nil {
            let json = try ArcaConformanceRunner.formatConnectorDigestsJson(digests)
            print("ARCANINE_CONNECTOR_DIGESTS_JSON=\(json)")
            fflush(stdout)
        }
    }
}
