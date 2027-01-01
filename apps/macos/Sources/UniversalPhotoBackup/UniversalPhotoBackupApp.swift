import SwiftUI

@main
struct UniversalPhotoBackupApp: App {
    @StateObject private var store = AppStore(
        demoMode: CommandLine.arguments.contains("--demo")
    )
    @Environment(\.openWindow) private var openWindow

    var body: some Scene {
        Window("Universal PhotoBackup", id: "main") {
            ContentView(store: store)
                .frame(minWidth: 920, minHeight: 620)
                .containerBackground(.ultraThinMaterial, for: .window)
        }
        Settings {
            SettingsView(store: store)
        }
        .windowResizability(.contentMinSize)
        MenuBarExtra("Universal PhotoBackup", systemImage: "photo.on.rectangle.angled") {
            if store.devices.isEmpty {
                Text("No Devices Connected")
            } else {
                ForEach(store.devices) { dev in
                    let sess = store.sessions[dev.udid]
                    Text("\(dev.name) (\(dev.connection.uppercased()))")
                    if let line = sess?.statusLine {
                        Text(line)
                            .font(.caption)
                    }
                    if let cfg = store.configs[dev.udid], let sess, !sess.isRunning, dev.connection != "offline" {
                        Button("Backup \(dev.name)") {
                            sess.startBackup(cfg: cfg)
                        }
                    }
                    Divider()
                }
            }
            Button("Open Universal PhotoBackup") {
                openWindow(id: "main")
                NSApp.activate(ignoringOtherApps: true)
            }
            Button("Quit") {
                NSApp.terminate(nil)
            }
        }
    }
}
