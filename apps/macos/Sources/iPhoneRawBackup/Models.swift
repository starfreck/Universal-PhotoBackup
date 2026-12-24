import Foundation
import AppKit

enum FileStatus: String, Codable, Hashable {
    case pending
    case backedUp = "backed_up"
    case archived
    case failed

    var label: String {
        switch self {
        case .pending: "Pending"
        case .backedUp: "Backed Up"
        case .archived: "On Disk Only"
        case .failed: "Failed"
        }
    }
}

struct ConnectedDevice: Codable, Identifiable, Hashable {
    let udid: String
    let deviceId: UInt32
    let name: String

    var id: String { udid }

    enum CodingKeys: String, CodingKey {
        case udid
        case deviceId = "device_id"
        case name
    }
}

struct MediaItemInfo: Codable, Identifiable, Hashable {
    let remotePath: String
    let fileName: String
    let size: UInt64
    let mtimeSecs: Int64
    var status: FileStatus
    var destName: String?

    var id: String { remotePath }

    enum CodingKeys: String, CodingKey {
        case remotePath = "remote_path"
        case fileName = "file_name"
        case size
        case mtimeSecs = "mtime_secs"
        case status
        case destName = "dest_name"
    }
}

struct DeviceConfig: Codable, Hashable {
    var backupDir: String
    var autoBackup: Bool = false
    var includeVideos: Bool = true
    var includeAae: Bool = false
    var pruneOrphanAae: Bool = true

    enum CodingKeys: String, CodingKey {
        case backupDir = "backup_dir"
        case autoBackup = "auto_backup"
        case includeVideos = "include_videos"
        case includeAae = "include_aae"
        case pruneOrphanAae = "prune_orphan_aae"
    }
}

enum FilterMode: String, CaseIterable, Identifiable {
    case all = "All"
    case pending = "Pending"
    case backedUp = "Backed Up"
    case archived = "On Disk Only"

    var id: String { rawValue }
}

enum ViewMode: String, CaseIterable, Identifiable {
    case grid = "Grid"
    case table = "Table"

    var id: String { rawValue }
}

final class WorkerClient {
    private let process: Process
    private let stdinPipe: Pipe
    private let stdoutPipe: Pipe

    init?(workerURL: URL, onEvent: @escaping @Sendable (Data) -> Void) {
        let proc = Process()
        proc.executableURL = workerURL
        let inPipe = Pipe()
        let outPipe = Pipe()
        proc.standardInput = inPipe
        proc.standardOutput = outPipe

        outPipe.fileHandleForReading.readabilityHandler = { handle in
            let data = handle.availableData
            guard !data.isEmpty, let text = String(data: data, encoding: .utf8) else { return }
            for line in text.split(separator: "\n") {
                if let lineData = line.data(using: .utf8) {
                    onEvent(lineData)
                }
            }
        }

        do {
            try proc.run()
            self.process = proc
            self.stdinPipe = inPipe
            self.stdoutPipe = outPipe
        } catch {
            return nil
        }
    }

    func send(_ payload: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: payload),
              var line = String(data: data, encoding: .utf8) else { return }
        line.append("\n")
        if let out = line.data(using: .utf8) {
            try? stdinPipe.fileHandleForWriting.write(contentsOf: out)
        }
    }

    deinit {
        send(["type": "shutdown"])
        process.terminate()
    }
}

@MainActor
final class DeviceSession: ObservableObject {
    let device: ConnectedDevice
    @Published var items: [MediaItemInfo] = []
    @Published var thumbnails: [String: URL] = [:]
    @Published var filter: FilterMode = .all
    @Published var viewMode: ViewMode = .grid
    @Published var isRunning = false
    @Published var statusLine = "Ready — click Scan to load photos"
    @Published var progressValue: Double = 0
    @Published var selectedItem: MediaItemInfo?
    @Published var showDeleteConfirm = false

    var mockSourceDir: String?
    private var worker: WorkerClient?
    private var completedBytes: UInt64 = 0
    private var totalPendingBytes: UInt64 = 0

    init(device: ConnectedDevice, workerURL: URL, mockSourceDir: String? = nil) {
        self.device = device
        self.mockSourceDir = mockSourceDir
        self.worker = WorkerClient(workerURL: workerURL) { [weak self] lineData in
            Task { @MainActor in
                if let obj = try? JSONSerialization.jsonObject(with: lineData) as? [String: Any] {
                    self?.handle(event: obj)
                }
            }
        }
    }

    func scan(cfg: DeviceConfig) {
        statusLine = "Scanning iPhone DCIM..."
        var cmd: [String: Any] = [
            "type": "scan",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "include_videos": cfg.includeVideos,
            "include_aae": cfg.includeAae,
        ]
        if let mockSourceDir { cmd["mock_source_dir"] = mockSourceDir }
        worker?.send(cmd)
    }

    func startBackup(cfg: DeviceConfig) {
        isRunning = true
        completedBytes = 0
        progressValue = 0
        statusLine = "Backing up pending raw photos..."
        var cmd: [String: Any] = [
            "type": "start_backup",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "include_videos": cfg.includeVideos,
            "include_aae": cfg.includeAae,
        ]
        if let mockSourceDir { cmd["mock_source_dir"] = mockSourceDir }
        worker?.send(cmd)
    }

    func cancel() {
        worker?.send(["type": "cancel"])
        isRunning = false
        statusLine = "Paused"
    }

    func verify(cfg: DeviceConfig) {
        isRunning = true
        statusLine = "Verifying BLAKE3 hashes..."
        worker?.send([
            "type": "verify_backup",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "prune_orphan_aae": cfg.pruneOrphanAae,
        ])
    }

    func importFolder(sourceDir: String, cfg: DeviceConfig) {
        isRunning = true
        statusLine = "Importing from \(URL(fileURLWithPath: sourceDir).lastPathComponent)..."
        worker?.send([
            "type": "import_folder",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "source_dir": sourceDir,
            "include_videos": cfg.includeVideos,
            "include_aae": cfg.includeAae,
        ])
    }

    func deleteFromDisk(item: MediaItemInfo, cfg: DeviceConfig) {
        guard let destName = item.destName else { return }
        worker?.send([
            "type": "delete_from_disk",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "remote_path": item.remotePath,
            "dest_name": destName,
            "remove_orphan_aae": cfg.pruneOrphanAae,
        ])
    }

    func requestThumbnails(for batch: [MediaItemInfo], cfg: DeviceConfig) {
        let req = batch.compactMap { item -> [Any]? in
            if thumbnails[item.remotePath] != nil { return nil }
            return [item.remotePath, item.size, item.mtimeSecs, item.destName as Any]
        }
        guard !req.isEmpty else { return }
        var cmd: [String: Any] = [
            "type": "generate_thumbnails",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "items": req,
        ]
        if let mockSourceDir { cmd["mock_source_dir"] = mockSourceDir }
        worker?.send(cmd)
    }

    private func handle(event: [String: Any]) {
        guard let type = event["type"] as? String else { return }
        switch type {
        case "scan_complete":
            if let data = try? JSONSerialization.data(withJSONObject: event["items"] ?? []),
               let decoded = try? JSONDecoder().decode([MediaItemInfo].self, from: data) {
                self.items = decoded
            }
            let total = event["total_files"] as? Int ?? 0
            let pending = event["pending_files"] as? Int ?? 0
            let backed = event["backed_up_files"] as? Int ?? 0
            let archived = event["archived_files"] as? Int ?? 0
            self.totalPendingBytes = (event["total_pending_bytes"] as? NSNumber)?.uint64Value ?? 0
            self.statusLine = "\(total) items • \(backed) on phone • \(archived) on disk only • \(pending) pending"
        case "file_progress":
            let name = event["dest_name"] as? String ?? ""
            let written = (event["bytes_written"] as? NSNumber)?.uint64Value ?? 0
            if totalPendingBytes > 0 {
                progressValue = min(1.0, Double(completedBytes + written) / Double(totalPendingBytes))
            }
            statusLine = "Backing up \(name)..."
        case "file_completed":
            if let rp = event["remote_path"] as? String,
               let dn = event["dest_name"] as? String,
               let idx = items.firstIndex(where: { $0.remotePath == rp }) {
                completedBytes += items[idx].size
                items[idx].status = .backedUp
                items[idx].destName = dn
            }
        case "thumbnail_ready":
            if let rp = event["remote_path"] as? String,
               let tp = event["thumb_path"] as? String {
                thumbnails[rp] = URL(fileURLWithPath: tp)
            }
        case "backup_complete":
            isRunning = false
            progressValue = 1.0
            let copied = event["copied_count"] as? Int ?? 0
            let skipped = event["skipped_count"] as? Int ?? 0
            let failed = event["failed_count"] as? Int ?? 0
            statusLine = "Done: \(copied) copied, \(skipped) skipped, \(failed) failed"
        case "verify_complete":
            isRunning = false
            let ok = event["verified_count"] as? Int ?? 0
            let miss = event["missing_count"] as? Int ?? 0
            let corr = event["corrupted_count"] as? Int ?? 0
            statusLine = "Verified: \(ok) OK, \(miss) missing, \(corr) corrupted"
        case "deleted_from_disk":
            selectedItem = nil
            statusLine = "Deleted from disk"
        case "error":
            isRunning = false
            statusLine = "Error: \(event["message"] as? String ?? "unknown")"
        default:
            break
        }
    }
}

@MainActor
final class AppStore: ObservableObject {
    @Published var devices: [ConnectedDevice] = []
    @Published var configs: [String: DeviceConfig] = [:]
    @Published var sessions: [String: DeviceSession] = [:]
    @Published var selectedDeviceId: String?
    @Published var settingsDeviceId: String?

    let demoMode: Bool
    let workerURL: URL

    init(demoMode: Bool) {
        self.demoMode = demoMode
        self.workerURL = Self.resolveWorkerURL()
        self.configs = Self.loadConfigs()

        if demoMode {
            let demoSrc = Self.prepareDemoData(workerURL: workerURL, configs: &configs)
            let d1 = ConnectedDevice(udid: "00008140-001A2B3C4D5E0001", deviceId: 1, name: "Vasu's iPhone 16 Pro")
            let d2 = ConnectedDevice(udid: "00008130-009F8E7D6C5B0002", deviceId: 2, name: "Work iPhone 15")
            self.devices = [d1, d2]
            self.selectedDeviceId = d1.udid
            let s1 = DeviceSession(device: d1, workerURL: workerURL, mockSourceDir: demoSrc)
            if CommandLine.arguments.contains("--table") {
                s1.viewMode = .table
            }
            self.sessions[d1.udid] = s1
            if let cfg = configs[d1.udid] {
                s1.scan(cfg: cfg)
            }
        } else {
            Task { await pollDevicesLoop() }
        }
    }

    func pickFolder(for udid: String) -> String? {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = true
        panel.prompt = "Lock Backup Folder"
        guard panel.runModal() == .OK, let url = panel.url else { return nil }

        let lockProc = Process()
        lockProc.executableURL = workerURL
        lockProc.arguments = ["--lock-folder", url.path, udid]
        try? lockProc.run()
        lockProc.waitUntilExit()
        guard lockProc.terminationStatus == 0 else { return nil }

        var cfg = configs[udid] ?? DeviceConfig(backupDir: url.path)
        cfg.backupDir = url.path
        configs[udid] = cfg
        saveConfigs()
        return url.path
    }

    func saveConfigs() {
        let dir = Self.appSupportDir()
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        if let data = try? JSONEncoder().encode(configs) {
            try? data.write(to: dir.appendingPathComponent("devices.json"))
        }
    }

    private func pollDevicesLoop() async {
        while true {
            let list = await Task.detached(priority: .utility) { [workerURL] () -> [ConnectedDevice] in
                let proc = Process()
                proc.executableURL = workerURL
                proc.arguments = ["--list-devices"]
                let pipe = Pipe()
                proc.standardOutput = pipe
                guard (try? proc.run()) != nil else { return [] }
                proc.waitUntilExit()
                let data = pipe.fileHandleForReading.readDataToEndOfFile()
                return (try? JSONDecoder().decode([ConnectedDevice].self, from: data)) ?? []
            }.value

            self.devices = list
            for dev in list where sessions[dev.udid] == nil {
                let s = DeviceSession(device: dev, workerURL: workerURL)
                sessions[dev.udid] = s
                if let cfg = configs[dev.udid] {
                    s.scan(cfg: cfg)
                    if cfg.autoBackup { s.startBackup(cfg: cfg) }
                }
            }
            if selectedDeviceId == nil { selectedDeviceId = list.first?.udid }
            try? await Task.sleep(for: .seconds(2))
        }
    }

    private static func appSupportDir() -> URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first!
        return base.appendingPathComponent("iphone-backup")
    }

    private static func loadConfigs() -> [String: DeviceConfig] {
        let file = appSupportDir().appendingPathComponent("devices.json")
        guard let data = try? Data(contentsOf: file),
              let decoded = try? JSONDecoder().decode([String: DeviceConfig].self, from: data) else {
            return [:]
        }
        return decoded
    }

    private static func resolveWorkerURL() -> URL {
        if let bundled = Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("backup-worker"),
           FileManager.default.isExecutableFile(atPath: bundled.path) {
            return bundled
        }
        return URL(fileURLWithPath: "/Users/vasu/.gemini/antigravity/scratch/iphone-backup/target/debug/backup-worker")
    }

    private static func prepareDemoData(
        workerURL: URL,
        configs: inout [String: DeviceConfig]
    ) -> String {
        let fm = FileManager.default
        let base = fm.temporaryDirectory.appendingPathComponent("iphone-backup-macos-demo")
        let dcim = base.appendingPathComponent("iphone_dcim/DCIM/100APPLE")
        let dst1 = base.appendingPathComponent("backups/Vasu_iPhone_16_Pro")
        let dst2 = base.appendingPathComponent("backups/Work_iPhone_15")
        try? fm.removeItem(at: base)
        try? fm.createDirectory(at: dcim, withIntermediateDirectories: true)
        try? fm.createDirectory(at: dst1, withIntermediateDirectories: true)
        try? fm.createDirectory(at: dst2, withIntermediateDirectories: true)

        let colors: [NSColor] = [
            .systemBlue, .systemGreen, .systemOrange, .systemRed,
            .systemPurple, .systemPink, .systemTeal, .systemIndigo
        ]
        for (idx, color) in colors.enumerated() {
            let name = String(format: "IMG_%04d.PNG", idx + 1)
            let rep = NSBitmapImageRep(
                bitmapDataPlanes: nil,
                pixelsWide: 200,
                pixelsHigh: 150,
                bitsPerSample: 8,
                samplesPerPixel: 4,
                hasAlpha: true,
                isPlanar: false,
                colorSpaceName: .deviceRGB,
                bytesPerRow: 0,
                bitsPerPixel: 0
            )!
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
            color.setFill()
            NSBezierPath(rect: NSRect(x: 0, y: 0, width: 200, height: 150)).fill()
            NSGraphicsContext.restoreGraphicsState()
            if let png = rep.representation(using: .png, properties: [:]) {
                try? png.write(to: dcim.appendingPathComponent(name))
            }
        }
        try? Data("demo-heic".utf8).write(to: dcim.appendingPathComponent("IMG_0009.HEIC"))
        try? Data("demo-mov".utf8).write(to: dcim.appendingPathComponent("IMG_0010.MOV"))

        let udid1 = "00008140-001A2B3C4D5E0001"
        let udid2 = "00008130-009F8E7D6C5B0002"
        configs[udid1] = DeviceConfig(backupDir: dst1.path, autoBackup: true)
        configs[udid2] = DeviceConfig(backupDir: dst2.path, autoBackup: false)

        // Pre-backup first 4 items via backup-worker so UI shows both Backed Up and Pending.
        let seedSrc = base.appendingPathComponent("seed_dcim/DCIM/100APPLE")
        try? fm.createDirectory(at: seedSrc, withIntermediateDirectories: true)
        for i in 1...4 {
            let name = String(format: "IMG_%04d.PNG", i)
            try? fm.copyItem(at: dcim.appendingPathComponent(name), to: seedSrc.appendingPathComponent(name))
        }
        let proc = Process()
        proc.executableURL = workerURL
        let pipe = Pipe()
        proc.standardInput = pipe
        proc.standardOutput = Pipe()
        if (try? proc.run()) != nil {
            let cmd: [String: Any] = [
                "type": "start_backup",
                "udid": udid1,
                "backup_dir": dst1.path,
                "include_videos": true,
                "include_aae": false,
                "mock_source_dir": base.appendingPathComponent("seed_dcim").path
            ]
            if let data = try? JSONSerialization.data(withJSONObject: cmd),
               var line = String(data: data, encoding: .utf8) {
                line.append("\n{\"type\":\"shutdown\"}\n")
                try? pipe.fileHandleForWriting.write(contentsOf: Data(line.utf8))
            }
            proc.waitUntilExit()
        }

        return base.appendingPathComponent("iphone_dcim").path
    }
}
