// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "iPhoneRawBackup",
    platforms: [
        .macOS(.v26)
    ],
    targets: [
        .executableTarget(
            name: "iPhoneRawBackup",
            path: "Sources/iPhoneRawBackup"
        )
    ]
)
