// swift-tools-version:5.10
import PackageDescription

let package = Package(
    name: "Aftersweep",
    platforms: [.macOS(.v14)],
    dependencies: [
        // In-app updates. Only the app links it; AftersweepCore and the tests never import it.
        .package(url: "https://github.com/sparkle-project/Sparkle", exact: "2.11.0"),
    ],
    targets: [
        .target(name: "AftersweepCore"),
        .executableTarget(
            name: "Aftersweep",
            dependencies: ["AftersweepCore", .product(name: "Sparkle", package: "Sparkle")],
            // build.sh puts Sparkle.framework in Contents/Frameworks.
            linkerSettings: [.unsafeFlags(["-Xlinker", "-rpath", "-Xlinker", "@executable_path/../Frameworks"])]
        ),
        .testTarget(name: "AftersweepCoreTests", dependencies: ["AftersweepCore"]),
    ]
)
