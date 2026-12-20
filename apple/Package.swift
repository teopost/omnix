// swift-tools-version:5.9
// App Omnix per macOS (SwiftUI). La logica è in Rust (crates/omnix-core), esposta da
// crates/omnix-ffi come libreria statica: compilarla prima con ./build-app.sh (o
// `cargo build --release -p omnix-ffi` dalla radice del repository).
import PackageDescription

let package = Package(
    name: "Omnix",
    platforms: [.macOS(.v14)],
    dependencies: [
        .package(url: "https://github.com/migueldeicaza/SwiftTerm", from: "1.2.0"),
    ],
    targets: [
        // Intestazione C di omnix-ffi.
        .target(name: "COmnix", path: "Sources/COmnix"),
        .executableTarget(
            name: "Omnix",
            dependencies: ["COmnix", .product(name: "SwiftTerm", package: "SwiftTerm")],
            path: "Sources/Omnix",
            linkerSettings: [
                .unsafeFlags(["-L../target/release"]),
                .linkedLibrary("omnix_ffi"),
                .linkedLibrary("z"),
                .linkedFramework("Security"),
                .linkedFramework("CoreFoundation"),
                .linkedFramework("SystemConfiguration"),
            ]
        ),
    ]
)
