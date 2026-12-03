// swift-tools-version: 6.2

import PackageDescription

let package = Package(
    name: "Arca9Utility",
    platforms: [
        .macOS(.v26)
    ],
    products: [
        .executable(name: "Arca9Utility", targets: ["Arca9Utility"])
    ],
    dependencies: [
        .package(path: "../../connectors/swiftui")
    ],
    targets: [
        .executableTarget(
            name: "Arca9Utility",
            dependencies: [
                .product(name: "Arca9SwiftUI", package: "swiftui"),
                .product(name: "Arca9TestSupport", package: "swiftui")
            ],
            path: "Sources/Arca9Utility",
            swiftSettings: [
                .swiftLanguageMode(.v6)
            ]
        ),
        .testTarget(
            name: "Arca9UtilityTests",
            dependencies: [
                "Arca9Utility",
                .product(name: "Arca9SwiftUI", package: "swiftui")
            ],
            path: "Tests/Arca9UtilityTests",
            swiftSettings: [
                .swiftLanguageMode(.v6)
            ]
        )
    ]
)
