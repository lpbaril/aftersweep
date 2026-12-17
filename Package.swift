// swift-tools-version:5.10
import PackageDescription

let package = Package(
    name: "Aftersweep",
    platforms: [.macOS(.v14)],
    targets: [
        .target(name: "AftersweepCore"),
        .executableTarget(name: "Aftersweep", dependencies: ["AftersweepCore"]),
        .testTarget(name: "AftersweepCoreTests", dependencies: ["AftersweepCore"]),
    ]
)
