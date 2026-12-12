// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "HebiHost",
    platforms: [.iOS(.v16)],
    products: [.library(name: "HebiHost", targets: ["HebiHost"])],
    targets: [
        .systemLibrary(name: "hebi_iosFFI"),
        .target(name: "HebiHost", dependencies: ["hebi_iosFFI"],
                linkerSettings: [.linkedLibrary("hebi_ios")]),
        .testTarget(name: "HebiHostTests", dependencies: ["HebiHost"])
    ]
)
