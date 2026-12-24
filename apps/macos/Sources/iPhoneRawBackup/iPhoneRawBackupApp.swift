import SwiftUI

@main
struct iPhoneRawBackupApp: App {
    @StateObject private var store = AppStore(
        demoMode: CommandLine.arguments.contains("--demo")
    )

    var body: some Scene {
        WindowGroup {
            ContentView(store: store)
                .frame(minWidth: 920, minHeight: 620)
                .containerBackground(.ultraThinMaterial, for: .window)
        }
        Settings {
            SettingsView(store: store)
        }
    }
}
