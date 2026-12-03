// swift-tools-version: 6.2

import PackageDescription

let package = Package(
    name: "Arca9SwiftUI",
    platforms: [
        .macOS(.v26),
        .iOS(.v26)
    ],
    products: [
        .library(
            name: "Arca9Client",
            targets: ["Arca9Client"]
        ),
        .library(
            name: "Arca9SwiftUI",
            targets: ["Arca9SwiftUI"]
        ),
        .library(
            name: "Arca9TestSupport",
            targets: ["Arca9TestSupport"]
        )
    ],
    targets: [
        .target(
            name: "Arca9Client",
            dependencies: [],
            path: "Sources/Arca9Client",
            swiftSettings: [
                .swiftLanguageMode(.v6)
            ]
        ),
        .binaryTarget(
            name: "CArca9FFI",
            path: "build/CArca9FFI.xcframework"
        ),
        .target(
            name: "Arca9SwiftUI",
            dependencies: ["Arca9Client", "CArca9FFI"],
            path: "Sources/Arca9SwiftUI",
            swiftSettings: [
                .swiftLanguageMode(.v6)
            ]
        ),
        .target(
            name: "Arca9TestSupport",
            dependencies: ["Arca9Client", "Arca9SwiftUI"],
            path: "Sources/Arca9TestSupport",
            swiftSettings: [
                .swiftLanguageMode(.v6)
            ]
        ),
        .testTarget(
            name: "Arca9ClientTests",
            dependencies: ["Arca9Client"],
            path: "Tests/Arca9ClientTests",
            swiftSettings: [
                .swiftLanguageMode(.v6)
            ]
        ),
        .testTarget(
            name: "Arca9SwiftUITests",
            dependencies: ["Arca9SwiftUI", "Arca9TestSupport", "CArca9FFI"],
            path: "Tests/Arca9SwiftUITests",
            swiftSettings: [
                .swiftLanguageMode(.v6)
            ]
        )
    ]
)
