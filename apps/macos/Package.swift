// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "UniversalPhotoBackup",
    platforms: [
        .macOS(.v26)
    ],
    targets: [
        .executableTarget(
            name: "UniversalPhotoBackup",
            path: "Sources/UniversalPhotoBackup"
        )
    ]
)
