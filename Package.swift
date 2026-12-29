// swift-tools-version:5.10
// The macOS app. Build the Rust engine first: scripts/build-engine.sh.
import PackageDescription

// The bridge to the Rust engine: its C header, and the static library where
// scripts/build-engine.sh puts it.
var targets: [Target] = [
    .systemLibrary(name: "Tonewood", path: "crates/tonewood-ffi/include"),
    .target(
        name: "TonewoodShell",
        dependencies: ["Tonewood"],
        path: "app/Shell",
        linkerSettings: [
            .unsafeFlags(["-L\(Context.packageDirectory)/target/app-engine"]),
            .linkedLibrary("objc", .when(platforms: [.macOS])),
            .linkedLibrary("iconv", .when(platforms: [.macOS])),
        ]
    ),
    .testTarget(name: "ShellTests", dependencies: ["TonewoodShell"], path: "app/Tests/ShellTests"),
]

// The shell has no UI in it, so that it can also be tested on Linux.
#if os(macOS)
targets += [
    .target(name: "TonewoodUI", dependencies: ["TonewoodShell"], path: "app/UI"),
    .executableTarget(name: "TonewoodApp", dependencies: ["TonewoodUI"], path: "app/App"),
    .testTarget(name: "UITests", dependencies: ["TonewoodUI"], path: "app/Tests/UITests"),
]
#endif

let package = Package(name: "Tonewood", platforms: [.macOS(.v14)], targets: targets)
