import Foundation
import AppKit
import ImageIO
import AVFoundation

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
    let deviceClass: String
    let connection: String
    let platform: String

    var id: String { udid }

    var isAndroid: Bool {
        platform.lowercased() == "android"
            || deviceClass.lowercased() == "android"
            || udid.hasPrefix("android:")
    }

    var symbolName: String {
        if isAndroid {
            return "candybarphone"
        }
        switch deviceClass.lowercased() {
        case "ipad": return "ipad"
        case "ipod": return "ipodtouch"
        default: return "iphone"
        }
    }

    init(
        udid: String,
        deviceId: UInt32,
        name: String,
        deviceClass: String = "iPhone",
        connection: String = "usb",
        platform: String? = nil
    ) {
        self.udid = udid
        self.deviceId = deviceId
        self.name = name
        self.deviceClass = deviceClass
        self.connection = connection
        if let platform {
            self.platform = platform
        } else if deviceClass.lowercased() == "android" || udid.hasPrefix("android:") {
            self.platform = "android"
        } else {
            self.platform = "ios"
        }
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let udid = try c.decode(String.self, forKey: .udid)
        let deviceClass = try c.decodeIfPresent(String.self, forKey: .deviceClass) ?? "iPhone"
        let decodedPlatform = try c.decodeIfPresent(String.self, forKey: .platform)
        self.udid = udid
        self.deviceId = try c.decode(UInt32.self, forKey: .deviceId)
        self.name = try c.decode(String.self, forKey: .name)
        self.deviceClass = deviceClass
        self.connection = try c.decodeIfPresent(String.self, forKey: .connection) ?? "usb"
        self.platform = decodedPlatform ?? (deviceClass.lowercased() == "android" || udid.hasPrefix("android:") ? "android" : "ios")
    }

    enum CodingKeys: String, CodingKey {
        case udid
        case deviceId = "device_id"
        case name
        case deviceClass = "device_class"
        case connection
        case platform
    }
}

struct AiPersonInfo: Identifiable, Hashable {
    let clusterId: Int64
    var name: String
    let photoCount: Int
    let coverDestName: String?
    let coverX: Double
    let coverY: Double
    let coverW: Double
    let coverH: Double

    var id: Int64 { clusterId }
    var displayName: String {
        name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "Person #\(clusterId)" : name
    }
}

struct ReassignPersonRequest: Identifiable {
    let id = UUID()
    let sourceClusterId: Int64
    let remotePaths: [String]
}

struct MediaItemInfo: Codable, Identifiable, Hashable {
    let remotePath: String
    let fileName: String
    let size: UInt64
    let mtimeSecs: Int64
    var status: FileStatus
    var destName: String?
    var isLivePhoto: Bool?
    var liveVideoPath: String?
    var isScreenshot: Bool?
    var yearMonth: String?
    var location: String?

    var id: String { remotePath }
    var isAae: Bool { fileName.lowercased().hasSuffix(".aae") }

    enum CodingKeys: String, CodingKey {
        case remotePath = "remote_path"
        case fileName = "file_name"
        case size
        case mtimeSecs = "mtime_secs"
        case status
        case destName = "dest_name"
        case isLivePhoto = "is_live_photo"
        case liveVideoPath = "live_video_path"
        case isScreenshot = "is_screenshot"
        case yearMonth = "year_month"
        case location
    }
}

struct PlaceSummary: Identifiable, Hashable {
    let name: String
    let count: Int
    var id: String { name }
}

struct AiSkippedItem: Identifiable, Hashable {
    let blake3Hex: String
    let relPath: String
    let reason: String
    var id: String { blake3Hex }
}

struct AiDuplicateItem: Identifiable, Hashable {
    let remotePath: String
    let destName: String
    let fileSize: UInt64
    let mtimeSecs: Int64
    let similarity: Double
    var id: String { remotePath }
}

struct AiDuplicateGroup: Identifiable, Hashable {
    let id = UUID()
    let items: [AiDuplicateItem]
}

struct DeviceConfig: Codable, Hashable {
    var backupDir: String
    var autoBackup: Bool = false
    var includeVideos: Bool = true
    var includeAae: Bool = false
    var pruneOrphanAae: Bool = true
    var datePrefix: Bool = false
    var organizeByMonth: Bool = false
    var deviceName: String?
    var deviceClass: String?
    var platform: String?

    init(
        backupDir: String,
        autoBackup: Bool = false,
        includeVideos: Bool = true,
        includeAae: Bool = false,
        pruneOrphanAae: Bool = true,
        datePrefix: Bool = false,
        organizeByMonth: Bool = false,
        deviceName: String? = nil,
        deviceClass: String? = nil,
        platform: String? = nil
    ) {
        self.backupDir = backupDir
        self.autoBackup = autoBackup
        self.includeVideos = includeVideos
        self.includeAae = includeAae
        self.pruneOrphanAae = pruneOrphanAae
        self.datePrefix = datePrefix
        self.organizeByMonth = organizeByMonth
        self.deviceName = deviceName
        self.deviceClass = deviceClass
        self.platform = platform
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.backupDir = try c.decode(String.self, forKey: .backupDir)
        self.autoBackup = try c.decodeIfPresent(Bool.self, forKey: .autoBackup) ?? false
        self.includeVideos = try c.decodeIfPresent(Bool.self, forKey: .includeVideos) ?? true
        self.includeAae = try c.decodeIfPresent(Bool.self, forKey: .includeAae) ?? false
        self.pruneOrphanAae = try c.decodeIfPresent(Bool.self, forKey: .pruneOrphanAae) ?? true
        self.datePrefix = try c.decodeIfPresent(Bool.self, forKey: .datePrefix) ?? false
        self.organizeByMonth = try c.decodeIfPresent(Bool.self, forKey: .organizeByMonth) ?? false
        self.deviceName = try c.decodeIfPresent(String.self, forKey: .deviceName)
        self.deviceClass = try c.decodeIfPresent(String.self, forKey: .deviceClass)
        self.platform = try c.decodeIfPresent(String.self, forKey: .platform)
    }

    enum CodingKeys: String, CodingKey {
        case backupDir = "backup_dir"
        case autoBackup = "auto_backup"
        case includeVideos = "include_videos"
        case includeAae = "include_aae"
        case pruneOrphanAae = "prune_orphan_aae"
        case datePrefix = "date_prefix"
        case organizeByMonth = "organize_by_month"
        case deviceName = "device_name"
        case deviceClass = "device_class"
        case platform
    }
}

enum FilterMode: String, CaseIterable, Identifiable {
    case all = "All"
    case pending = "Pending"
    case backedUp = "Backed Up"
    case archived = "On Disk Only"
    case failed = "Failed"
    case aae = ".AAE"

    var id: String { rawValue }
}

enum ViewMode: String, CaseIterable, Identifiable {
    case grid = "Grid"
    case table = "Table"

    var id: String { rawValue }
}

enum SortOrder: String, CaseIterable {
    case newest = "Newest First"
    case oldest = "Oldest First"
    case name = "Name (A–Z)"
    case largest = "Largest First"
}

enum LibrarySection: String, CaseIterable, Identifiable {
    case photos = "Photos"
    case people = "People"

    var id: String { rawValue }
}

private final class LineBuffer: @unchecked Sendable {
    private let lock = NSLock()
    private var data = Data()

    func appendAndDrainLines(_ chunk: Data) -> [Data] {
        lock.lock()
        defer { lock.unlock() }
        data.append(chunk)
        var lines: [Data] = []
        while let nl = data.firstIndex(of: 0x0A) {
            let lineData = data.subdata(in: data.startIndex..<nl)
            data.removeSubrange(data.startIndex...nl)
            if !lineData.isEmpty {
                lines.append(lineData)
            }
        }
        return lines
    }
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

        let lineBuffer = LineBuffer()
        outPipe.fileHandleForReading.readabilityHandler = { handle in
            let chunk = handle.availableData
            if chunk.isEmpty {
                handle.readabilityHandler = nil
                return
            }
            for lineData in lineBuffer.appendAndDrainLines(chunk) {
                onEvent(lineData)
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
final class ThumbnailStore: ObservableObject {
    @Published var urls: [String: URL] = [:]
    @Published var directReady: Set<String> = []
    @Published var avatarUrls: [Int64: URL] = [:]
    @Published var avatarDirectReady: Set<Int64> = []
    private let imageCache = NSCache<NSString, NSImage>()
    private let directCache: NSCache<NSString, NSImage> = {
        let c = NSCache<NSString, NSImage>()
        c.countLimit = 1200
        return c
    }()
    private let avatarDirectCache: NSCache<NSNumber, NSImage> = {
        let c = NSCache<NSNumber, NSImage>()
        c.countLimit = 400
        return c
    }()

    func hasThumbnail(for remotePath: String) -> Bool {
        urls[remotePath] != nil || directCache.object(forKey: remotePath as NSString) != nil
    }

    func setDirectImages(_ batch: [(String, NSImage)]) {
        for (rp, img) in batch {
            directCache.setObject(img, forKey: rp as NSString)
            directReady.insert(rp)
        }
    }

    func hasAvatar(for clusterId: Int64) -> Bool {
        avatarUrls[clusterId] != nil || avatarDirectCache.object(forKey: NSNumber(value: clusterId)) != nil
    }

    func setDirectAvatars(_ batch: [(Int64, NSImage)]) {
        for (cid, img) in batch {
            avatarDirectCache.setObject(img, forKey: NSNumber(value: cid))
            avatarDirectReady.insert(cid)
        }
    }

    func invalidateAvatar(for clusterId: Int64) {
        avatarDirectCache.removeObject(forKey: NSNumber(value: clusterId))
        avatarDirectReady.remove(clusterId)
        avatarUrls.removeValue(forKey: clusterId)
    }

    func avatarImage(for clusterId: Int64) -> NSImage? {
        if let direct = avatarDirectCache.object(forKey: NSNumber(value: clusterId)) {
            return direct
        }
        guard let url = avatarUrls[clusterId] else { return nil }
        let key = url.path as NSString
        if let cached = imageCache.object(forKey: key) {
            return cached
        }
        guard let img = NSImage(contentsOf: url) else { return nil }
        imageCache.setObject(img, forKey: key)
        return img
    }

    func cachedImage(for remotePath: String) -> NSImage? {
        if let direct = directCache.object(forKey: remotePath as NSString) {
            return direct
        }
        guard let url = urls[remotePath] else { return nil }
        let key = url.path as NSString
        if let cached = imageCache.object(forKey: key) {
            return cached
        }
        guard let img = NSImage(contentsOf: url) else { return nil }
        imageCache.setObject(img, forKey: key)
        return img
    }
}

@MainActor
final class DeviceSession: ObservableObject {
    let device: ConnectedDevice
    let thumbStore = ThumbnailStore()
    @Published var items: [MediaItemInfo] = [] {
        didSet {
            rebuildItemCounts()
            rebuildFilteredItems()
        }
    }
    @Published private(set) var filteredItems: [MediaItemInfo] = []
    @Published private(set) var failedCount: Int = 0
    @Published private(set) var backedUpOnDeviceItems: [MediaItemInfo] = []
    @Published var filter: FilterMode = .all {
        didSet { rebuildFilteredItems() }
    }
    @Published var viewMode: ViewMode = .grid
    @Published var activeSection: LibrarySection = .photos {
        didSet { rebuildFilteredItems() }
    }
    @Published var peopleShowSinglePhoto: Bool = false
    @Published var peopleSearchText: String = ""
    @Published var searchText: String = "" {
        didSet { rebuildFilteredItems() }
    }
    @Published var isRunning = false
    @Published var isVerifying = false
    @Published var isImporting = false
    @Published var isCancelling = false
    @Published var isPaused = false
    @Published var isDriveDisconnected = false
    @Published var statusLine = "Ready. Click Scan to load photos"
    @Published var activityDetail = ""
    @Published var progressValue: Double = 0
    @Published var selectedItem: MediaItemInfo?
    @Published var selectedIds: Set<String> = []
    @Published var inspectorImage: NSImage?
    @Published var freeSpaceBytes: UInt64?
    @Published var dedupSavedBytes: UInt64 = 0
    @Published var dedupSavedCount: UInt64 = 0
    @Published var lastBackupAt: Date?
    @Published var showDeleteConfirm = false
    @Published var showFreePhoneConfirm = false
    @Published var importAlertTitle: String?
    @Published var importAlertMessage: String?

    // Local On-Device AI (Opt-In semantic search via selectable model packs)
    @Published var aiReady: Bool = false
    @Published var aiModelsBytes: UInt64 = 0
    @Published var aiDbPackId: String?
    @Published var aiLightReady: Bool = false
    @Published var aiAccurateReady: Bool = false
    @Published var aiUltraReady: Bool = false
    @Published var aiLightBytes: UInt64 = 0
    @Published var aiAccurateBytes: UInt64 = 0
    @Published var aiUltraBytes: UInt64 = 0
    @Published var aiDownloading: Bool = false
    @Published var aiDownloadProgress: Double = 0
    @Published var aiDownloadDetail: String = ""
    @Published var aiIndexedCount: Int = 0
    @Published var aiTotalCount: Int = 0
    @Published var aiVideoIndexedCount: Int = 0
    @Published var aiVideoTotalCount: Int = 0
    @Published var aiIndexProgressDone: Int = 0
    @Published var aiIndexProgressTotal: Int = 0
    @Published var aiPeopleCount: Int = 0
    @Published var aiPeople: [AiPersonInfo] = []
    @Published private(set) var quickPeople: [AiPersonInfo] = []
    @Published var selectedPersonClusterId: Int64?
    @Published var loadingPersonClusterId: Int64?
    @Published var personFilterPaths: Set<String> = []
    @Published var aiDbBytes: UInt64 = 0
    @Published var aiIndexing: Bool = false
    @Published var aiUnindexedDismissed: Bool = false
    @Published var aiNoticeMessage: String?
    @Published var aiSkippedItems: [AiSkippedItem] = []
    @Published var showSkippedSheet: Bool = false
    @Published var aiDuplicateGroups: [AiDuplicateGroup] = []
    @Published var showDuplicatesSheet: Bool = false
    @Published var lastSelectedAnchorId: String?
    @Published var places: [PlaceSummary] = []
    @Published var selectedPlace: String? { didSet { rebuildFilteredItems() } }
    @Published var sortOrder: SortOrder = .newest { didSet { rebuildFilteredItems() } }
    @Published var jumpToItemId: String?
    @Published var aiSearchScores: [String: Double] = [:]
    @Published var aiSearchTimestamps: [String: UInt64] = [:]
    @Published var aiSearchQuery: String = ""
    @Published var renamingPerson: AiPersonInfo?
    @Published var renamePersonDraft: String = ""
    @Published var mergingPerson: AiPersonInfo?
    @Published var reassignRequest: ReassignPersonRequest?
    @Published var showPeopleSheet: Bool = false
    var personPathsCache: [Int64: Set<String>] = [:]
    private var requestedAvatars: Set<Int64> = []
    private var localAvatarQueue: [(AiPersonInfo, URL)] = []
    private var localAvatarTask: Task<Void, Never>?
    var onAiGlobalEvent: (([String: Any]) -> Void)?

    var mockSourceDir: String?
    private var didRescanForPlaces: Bool = false
    private var worker: WorkerClient?
    private var lastConfig: DeviceConfig?
    private var inspectorLoadTask: Task<Void, Never>?
    private var inspectorLoadKey: String?
    private var requestedThumbs: Set<String> = []
    private var localThumbQueue: [(MediaItemInfo, URL)] = []
    private var localThumbTask: Task<Void, Never>?
    private var lastRunFailedPaths: Set<String> = []
    private var pendingThumbBatch: [MediaItemInfo] = []
    private var thumbFlushTask: Task<Void, Never>?
    private var aiSearchTask: Task<Void, Never>?
    private var transferStartedAt: Date?
    private var completedBytes: UInt64 = 0
    private var currentFileSize: UInt64 = 0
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
        lastConfig = cfg
        isDriveDisconnected = false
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
        refreshAiStatus(cfg: cfg)
        if !cfg.backupDir.isEmpty {
            worker?.send(["type": "index_places", "udid": device.udid, "backup_dir": cfg.backupDir])
        }
    }

    func refreshAiStatus(cfg: DeviceConfig, packId: String? = nil) {
        lastConfig = cfg
        let effPack = packId ?? UserDefaults.standard.string(forKey: "ai_pack_id") ?? "light"
        var cmd: [String: Any] = ["type": "ai_status", "udid": device.udid, "pack_id": effPack]
        if !cfg.backupDir.isEmpty {
            cmd["backup_dir"] = cfg.backupDir
            worker?.send(["type": "ai_list_people", "udid": device.udid, "backup_dir": cfg.backupDir])
        }
        worker?.send(cmd)
    }

    func downloadAiModels(cfg: DeviceConfig?, packId: String? = nil) {
        let effPack = packId ?? UserDefaults.standard.string(forKey: "ai_pack_id") ?? "light"
        aiDownloading = true
        aiDownloadProgress = 0
        aiDownloadDetail = "Starting download..."
        var cmd: [String: Any] = ["type": "ai_download_models", "udid": device.udid, "pack_id": effPack]
        if let dir = cfg?.backupDir, !dir.isEmpty { cmd["backup_dir"] = dir }
        worker?.send(cmd)
    }

    func deleteAiModels(cfg: DeviceConfig?, packId: String? = nil) {
        var cmd: [String: Any] = ["type": "ai_delete_models", "udid": device.udid]
        if let dir = cfg?.backupDir, !dir.isEmpty { cmd["backup_dir"] = dir }
        if let packId { cmd["pack_id"] = packId }
        worker?.send(cmd)
        if packId == nil {
            aiReady = false
            aiModelsBytes = 0
            aiLightReady = false
            aiAccurateReady = false
            aiLightBytes = 0
            aiAccurateBytes = 0
            aiIndexing = false
            aiDownloading = false
            clearAiSearch()
        }
    }

    func startAiIndex(cfg: DeviceConfig, indexFaces: Bool = true, indexVideos: Bool = true, packId: String? = nil) {
        guard !cfg.backupDir.isEmpty else { return }
        let effPack = packId ?? UserDefaults.standard.string(forKey: "ai_pack_id") ?? "light"
        lastConfig = cfg
        aiIndexing = true
        aiUnindexedDismissed = false
        aiNoticeMessage = nil
        aiIndexProgressDone = aiIndexedCount + (indexVideos ? aiVideoIndexedCount : 0)
        aiIndexProgressTotal = max(1, aiTotalCount + (indexVideos ? aiVideoTotalCount : 0))
        worker?.send([
            "type": "ai_start_index",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "index_faces": indexFaces,
            "index_videos": indexVideos,
            "pack_id": effPack,
        ])
    }

    func rebuildItemCounts() {
        var failed = 0
        var backed: [MediaItemInfo] = []
        backed.reserveCapacity(items.count / 2)
        for item in items {
            if item.status == .failed { failed += 1 }
            if item.status == .backedUp && !item.isAae {
                backed.append(item)
            }
        }
        failedCount = failed
        backedUpOnDeviceItems = backed
    }

    func rebuildFilteredItems() {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        let aiEnabled = UserDefaults.standard.bool(forKey: "ai_search_enabled")
        let useAi = aiEnabled && query.count >= 2 && aiSearchQuery == query && !aiSearchScores.isEmpty
        let hasPersonFilter = activeSection == .people && selectedPersonClusterId != nil
        var matches: [MediaItemInfo] = []
        matches.reserveCapacity(hasPersonFilter ? personFilterPaths.count : items.count)
        for item in items {
            let matchesFilter: Bool = if hasPersonFilter {
                !item.isAae
            } else {
                switch filter {
                case .all: !item.isAae
                case .pending: !item.isAae && item.status == .pending
                case .backedUp: !item.isAae && item.status == .backedUp
                case .archived: !item.isAae && item.status == .archived
                case .failed: item.status == .failed
                case .aae: item.isAae
                }
            }
            if !matchesFilter { continue }
            if hasPersonFilter && !personFilterPaths.contains(item.remotePath) {
                continue
            }
            if let selPlace = selectedPlace, item.location != selPlace {
                continue
            }
            if !query.isEmpty {
                let nameHit = item.fileName.localizedCaseInsensitiveContains(query)
                let locHit = item.location?.localizedCaseInsensitiveContains(query) ?? false
                let aiHit = useAi && aiSearchScores[item.remotePath] != nil
                if !nameHit && !locHit && !aiHit { continue }
            }
            matches.append(item)
        }
        if useAi {
            matches.sort { a, b in
                let aName = a.fileName.localizedCaseInsensitiveContains(query) ? 10.0 : 0.0
                let bName = b.fileName.localizedCaseInsensitiveContains(query) ? 10.0 : 0.0
                let aScore = aName + (aiSearchScores[a.remotePath] ?? 0)
                let bScore = bName + (aiSearchScores[b.remotePath] ?? 0)
                if aScore != bScore { return aScore > bScore }
                return a.mtimeSecs > b.mtimeSecs
            }
        } else {
            matches.sort { a, b in
                switch sortOrder {
                case .newest:
                    if a.mtimeSecs != b.mtimeSecs { return a.mtimeSecs > b.mtimeSecs }
                    return a.fileName.localizedStandardCompare(b.fileName) == .orderedAscending
                case .oldest:
                    if a.mtimeSecs != b.mtimeSecs { return a.mtimeSecs < b.mtimeSecs }
                    return a.fileName.localizedStandardCompare(b.fileName) == .orderedAscending
                case .name:
                    return a.fileName.localizedStandardCompare(b.fileName) == .orderedAscending
                case .largest:
                    if a.size != b.size { return a.size > b.size }
                    return a.mtimeSecs > b.mtimeSecs
                }
            }
        }
        filteredItems = matches
    }

    var availableYears: [Int] {
        var years = Set<Int>()
        let cal = Calendar(identifier: .gregorian)
        for item in filteredItems where item.mtimeSecs > 0 {
            let y = cal.component(.year, from: Date(timeIntervalSince1970: TimeInterval(item.mtimeSecs)))
            if y >= 1970 && y <= 2100 { years.insert(y) }
        }
        return years.sorted(by: >)
    }

    func firstItemId(forYear year: Int) -> String? {
        let cal = Calendar(identifier: .gregorian)
        return filteredItems.first { item in
            guard item.mtimeSecs > 0 else { return false }
            return cal.component(.year, from: Date(timeIntervalSince1970: TimeInterval(item.mtimeSecs))) == year
        }?.id
    }

    func rebuildQuickPeople() {
        let maxChips = 60
        if aiPeople.count <= maxChips {
            quickPeople = aiPeople
            return
        }
        var out: [AiPersonInfo] = []
        out.reserveCapacity(maxChips)
        var seen = Set<Int64>()
        if let selId = selectedPersonClusterId,
           let sel = aiPeople.first(where: { $0.clusterId == selId }) {
            out.append(sel)
            seen.insert(sel.clusterId)
        }
        for p in aiPeople where !p.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            if out.count >= maxChips { break }
            if seen.insert(p.clusterId).inserted {
                out.append(p)
            }
        }
        for p in aiPeople where p.photoCount >= 2 || out.count < 24 {
            if out.count >= maxChips { break }
            if seen.insert(p.clusterId).inserted {
                out.append(p)
            }
        }
        quickPeople = out
    }

    func selectPerson(_ clusterId: Int64?, cfg: DeviceConfig) {
        guard let clusterId else {
            loadingPersonClusterId = nil
            selectedPersonClusterId = nil
            personFilterPaths = []
            rebuildFilteredItems()
            rebuildQuickPeople()
            return
        }
        activeSection = .people
        if let cached = personPathsCache[clusterId] {
            loadingPersonClusterId = nil
            selectedPersonClusterId = clusterId
            personFilterPaths = cached
            rebuildFilteredItems()
            rebuildQuickPeople()
            return
        }
        guard !cfg.backupDir.isEmpty else { return }
        loadingPersonClusterId = clusterId
        worker?.send([
            "type": "ai_person_photos",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "cluster_id": clusterId,
        ])
    }

    func unassignPhotosFromPerson(clusterId: Int64, remotePaths: [String], cfg: DeviceConfig) {
        guard !cfg.backupDir.isEmpty, !remotePaths.isEmpty else { return }
        personPathsCache.removeValue(forKey: clusterId)
        let rm = Set(remotePaths)
        if selectedPersonClusterId == clusterId {
            personFilterPaths.subtract(rm)
            selectedIds.subtract(rm)
            if let sel = selectedItem, rm.contains(sel.remotePath) {
                selectedItem = nil
            }
            rebuildFilteredItems()
        }
        thumbStore.invalidateAvatar(for: clusterId)
        requestedAvatars.remove(clusterId)
        worker?.send([
            "type": "ai_unassign_face",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "cluster_id": clusterId,
            "remote_paths": remotePaths,
        ])
    }

    func reassignPhotosPerson(sourceClusterId: Int64, targetClusterId: Int64, remotePaths: [String], cfg: DeviceConfig) {
        guard !cfg.backupDir.isEmpty, !remotePaths.isEmpty, sourceClusterId != targetClusterId else { return }
        personPathsCache.removeValue(forKey: sourceClusterId)
        personPathsCache.removeValue(forKey: targetClusterId)
        let rm = Set(remotePaths)
        if selectedPersonClusterId == sourceClusterId {
            personFilterPaths.subtract(rm)
            selectedIds.subtract(rm)
            if let sel = selectedItem, rm.contains(sel.remotePath) {
                selectedItem = nil
            }
            rebuildFilteredItems()
        }
        thumbStore.invalidateAvatar(for: sourceClusterId)
        requestedAvatars.remove(sourceClusterId)
        worker?.send([
            "type": "ai_reassign_face",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "source_cluster_id": sourceClusterId,
            "target_cluster_id": targetClusterId,
            "remote_paths": remotePaths,
        ])
    }

    func requestFaceAvatars(for people: [AiPersonInfo], cfg: DeviceConfig) {
        guard !cfg.backupDir.isEmpty else { return }
        let baseDir = URL(fileURLWithPath: cfg.backupDir)
        var added = false
        for person in people {
            if thumbStore.hasAvatar(for: person.clusterId) || requestedAvatars.contains(person.clusterId) {
                continue
            }
            guard let dn = person.coverDestName else { continue }
            requestedAvatars.insert(person.clusterId)
            localAvatarQueue.append((person, baseDir.appendingPathComponent(dn)))
            added = true
        }
        if added && localAvatarTask == nil {
            pumpLocalAvatars(cfg: cfg)
        }
    }

    private func pumpLocalAvatars(cfg: DeviceConfig) {
        guard !localAvatarQueue.isEmpty else {
            localAvatarTask = nil
            return
        }
        let count = min(32, localAvatarQueue.count)
        let slice = Array(localAvatarQueue.suffix(count).reversed())
        localAvatarQueue.removeLast(count)

        localAvatarTask = Task.detached(priority: .userInitiated) { [weak self] in
            var decoded: [(Int64, CGImage)] = []
            var fallback: [AiPersonInfo] = []
            await withTaskGroup(of: (AiPersonInfo, CGImage?).self) { group in
                var inFlight = 0
                for (person, url) in slice {
                    if inFlight >= 8, let first = await group.next() {
                        inFlight -= 1
                        if let cg = first.1 {
                            decoded.append((first.0.clusterId, cg))
                        } else {
                            fallback.append(first.0)
                        }
                    }
                    inFlight += 1
                    group.addTask {
                        (person, Self.cropFaceAvatarSync(url: url, person: person))
                    }
                }
                for await pair in group {
                    if let cg = pair.1 {
                        decoded.append((pair.0.clusterId, cg))
                    } else {
                        fallback.append(pair.0)
                    }
                }
            }
            await MainActor.run { [weak self] in
                guard let self else { return }
                if !decoded.isEmpty {
                    let imgs = decoded.map { (cid, cg) -> (Int64, NSImage) in
                        self.requestedAvatars.remove(cid)
                        return (cid, NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height)))
                    }
                    self.thumbStore.setDirectAvatars(imgs)
                }
                if !fallback.isEmpty {
                    let items: [[Any]] = fallback.compactMap { p in
                        guard let dn = p.coverDestName else { return nil }
                        return [p.clusterId, dn, p.coverX, p.coverY, p.coverW, p.coverH]
                    }
                    if !items.isEmpty {
                        self.worker?.send([
                            "type": "ai_generate_face_thumbs",
                            "udid": self.device.udid,
                            "backup_dir": cfg.backupDir,
                            "items": items,
                        ])
                    }
                }
                self.localAvatarTask = nil
                self.pumpLocalAvatars(cfg: cfg)
            }
        }
    }

    nonisolated private static func cropFaceAvatarSync(url: URL, person: AiPersonInfo) -> CGImage? {
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        let opts: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 768,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let src = CGImageSourceCreateWithURL(url as CFURL, nil),
              let cg = CGImageSourceCreateThumbnailAtIndex(src, 0, opts as CFDictionary) else {
            return nil
        }
        let iw = Double(cg.width)
        let ih = Double(cg.height)
        guard iw > 1, ih > 1 else { return cg }
        let fw = max(0.05, person.coverW)
        let fh = max(0.05, person.coverH)
        let cx = min(1.0, max(0.0, person.coverX + fw * 0.5)) * iw
        let cy = min(1.0, max(0.0, person.coverY + fh * 0.5)) * ih
        let side = min(min(iw, ih), max(64.0, max(fw * iw, fh * ih) * 1.9))
        let rx = min(max(0.0, iw - side), max(0.0, cx - side * 0.5))
        let ry = min(max(0.0, ih - side), max(0.0, cy - side * 0.5))
        let rect = CGRect(x: rx, y: ry, width: side, height: side).integral
        return cg.cropping(to: rect) ?? cg
    }

    func renamePerson(clusterId: Int64, name: String, cfg: DeviceConfig) {
        guard !cfg.backupDir.isEmpty else { return }
        worker?.send([
            "type": "ai_rename_person",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "cluster_id": clusterId,
            "name": name,
        ])
    }

    func mergePeople(sourceClusterId: Int64, targetClusterId: Int64, cfg: DeviceConfig) {
        guard !cfg.backupDir.isEmpty, sourceClusterId != targetClusterId else { return }
        personPathsCache.removeValue(forKey: sourceClusterId)
        personPathsCache.removeValue(forKey: targetClusterId)
        selectedPersonClusterId = targetClusterId
        worker?.send([
            "type": "ai_merge_people",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "source_cluster_id": sourceClusterId,
            "target_cluster_id": targetClusterId,
        ])
        selectPerson(targetClusterId, cfg: cfg)
    }

    func hidePerson(clusterId: Int64, cfg: DeviceConfig) {
        guard !cfg.backupDir.isEmpty else { return }
        personPathsCache.removeValue(forKey: clusterId)
        if selectedPersonClusterId == clusterId {
            selectedPersonClusterId = nil
            loadingPersonClusterId = nil
            personFilterPaths = []
            rebuildFilteredItems()
        }
        worker?.send([
            "type": "ai_hide_person",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "cluster_id": clusterId,
            "hidden": true,
        ])
    }

    func pauseAiIndex() {
        worker?.send(["type": "ai_pause_index", "udid": device.udid])
        aiIndexing = false
    }

    func clearAiIndex(cfg: DeviceConfig) {
        guard !cfg.backupDir.isEmpty else { return }
        worker?.send([
            "type": "ai_clear_index",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
        ])
        aiIndexedCount = 0
        aiVideoIndexedCount = 0
        aiPeopleCount = 0
        aiPeople = []
        quickPeople = []
        selectedPersonClusterId = nil
        loadingPersonClusterId = nil
        personFilterPaths = []
        personPathsCache.removeAll()
        aiDbBytes = 0
        clearAiSearch()
        rebuildFilteredItems()
    }

    func clearAiSearch() {
        aiSearchTask?.cancel()
        aiSearchTask = nil
        aiSearchQuery = ""
        aiSearchScores = [:]
        aiSearchTimestamps = [:]
        rebuildFilteredItems()
    }

    func scheduleAiSearch(query: String, cfg: DeviceConfig) {
        aiSearchTask?.cancel()
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 2, !cfg.backupDir.isEmpty, aiReady, (aiIndexedCount + aiVideoIndexedCount) > 0 else {
            aiSearchQuery = ""
            aiSearchScores = [:]
            aiSearchTimestamps = [:]
            rebuildFilteredItems()
            return
        }
        aiSearchTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(220))
            guard !Task.isCancelled, let self else { return }
            let effPack = UserDefaults.standard.string(forKey: "ai_pack_id") ?? "light"
            self.worker?.send([
                "type": "ai_search",
                "udid": self.device.udid,
                "backup_dir": cfg.backupDir,
                "query": trimmed,
                "limit": 200,
                "pack_id": effPack,
            ])
        }
    }

    func startBackup(cfg: DeviceConfig, onlyRemotePaths: [String]? = nil) {
        lastConfig = cfg
        lastRunFailedPaths.removeAll()
        isRunning = true
        isVerifying = false
        isImporting = false
        isCancelling = false
        isPaused = false
        completedBytes = 0
        progressValue = 0
        transferStartedAt = Date()
        if let only = onlyRemotePaths, !only.isEmpty {
            let set = Set(only)
            totalPendingBytes = items.filter { set.contains($0.remotePath) && ($0.status == .pending || $0.status == .failed) }.reduce(0) { $0 + $1.size }
            statusLine = "Backing up \(only.count) selected item(s)..."
        } else {
            statusLine = "Backing up pending raw photos..."
        }
        var cmd: [String: Any] = [
            "type": "start_backup",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "include_videos": cfg.includeVideos,
            "include_aae": cfg.includeAae,
            "date_prefix": cfg.datePrefix,
            "organize_by_month": cfg.organizeByMonth,
        ]
        if let onlyRemotePaths, !onlyRemotePaths.isEmpty {
            cmd["only_remote_paths"] = onlyRemotePaths
        }
        if let mockSourceDir { cmd["mock_source_dir"] = mockSourceDir }
        worker?.send(cmd)
    }

    func retryFailed(cfg: DeviceConfig) {
        let failed = items.filter { $0.status == .failed }.map(\.remotePath)
        guard !failed.isEmpty else { return }
        startBackup(cfg: cfg, onlyRemotePaths: failed)
    }

    func freeUpPhoneSpace(cfg: DeviceConfig, remotePaths: [String]) {
        guard !remotePaths.isEmpty else { return }
        lastConfig = cfg
        isRunning = true
        isVerifying = false
        progressValue = 0
        statusLine = "Verifying backups and freeing space on \(device.name)..."
        var cmd: [String: Any] = [
            "type": "delete_from_device",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "remote_paths": remotePaths,
        ]
        if let mockSourceDir { cmd["mock_source_dir"] = mockSourceDir }
        worker?.send(cmd)
    }

    func migrateLayout(cfg: DeviceConfig) {
        lastConfig = cfg
        isRunning = true
        statusLine = cfg.organizeByMonth ? "Organizing existing files into YYYY/MM..." : "Migrating files to Flat layout..."
        worker?.send([
            "type": "migrate_layout",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "organize_by_month": cfg.organizeByMonth,
            "date_prefix": cfg.datePrefix,
        ])
    }

    func cancel() {
        guard isRunning, !isCancelling else { return }
        isCancelling = true
        statusLine = "Pausing..."
        worker?.send(["type": "cancel"])
    }

    func verify(cfg: DeviceConfig, sampleLimit: Int? = nil) {
        lastConfig = cfg
        isRunning = true
        isVerifying = true
        isImporting = false
        isCancelling = false
        isPaused = false
        progressValue = 0
        transferStartedAt = Date()
        statusLine = sampleLimit.map { "Quick verifying newest \($0) files..." } ?? "Verifying BLAKE3 hashes..."
        var cmd: [String: Any] = [
            "type": "verify_backup",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "prune_orphan_aae": cfg.pruneOrphanAae,
        ]
        if let sampleLimit { cmd["sample_limit"] = sampleLimit }
        worker?.send(cmd)
    }

    func mirrorBackup(cfg: DeviceConfig, destDir: String) {
        guard !cfg.backupDir.isEmpty, !destDir.isEmpty else { return }
        statusLine = "Mirroring backup to second drive..."
        worker?.send([
            "type": "mirror_backup",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "dest_dir": destDir,
        ])
    }

    func exportFiles(cfg: DeviceConfig, destDir: String, remotePaths: [String]) {
        guard !cfg.backupDir.isEmpty, !destDir.isEmpty, !remotePaths.isEmpty else { return }
        statusLine = "Exporting \(remotePaths.count) item(s)..."
        worker?.send([
            "type": "export_files",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "dest_dir": destDir,
            "remote_paths": remotePaths,
        ])
    }

    func loadSkippedFiles(cfg: DeviceConfig) {
        guard !cfg.backupDir.isEmpty else { return }
        showSkippedSheet = true
        worker?.send([
            "type": "ai_list_skipped",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
        ])
    }

    func findNearDuplicates(cfg: DeviceConfig) {
        guard !cfg.backupDir.isEmpty else { return }
        showDuplicatesSheet = true
        worker?.send([
            "type": "ai_find_duplicates",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "min_similarity": 0.96,
            "max_window_secs": 86_400,
        ])
    }

    func importFolder(sourceDir: String, cfg: DeviceConfig, deleteSource: Bool = false) {
        lastConfig = cfg
        isRunning = true
        isVerifying = false
        isImporting = true
        isCancelling = false
        isPaused = false
        progressValue = 0.01
        let name = URL(fileURLWithPath: sourceDir).lastPathComponent
        activityDetail = "Scanning \(name)..."
        transferStartedAt = Date()
        statusLine = activityDetail
        importAlertTitle = nil
        importAlertMessage = nil
        worker?.send([
            "type": "import_folder",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "source_dir": sourceDir,
            "include_videos": cfg.includeVideos,
            "include_aae": cfg.includeAae,
            "date_prefix": cfg.datePrefix,
            "organize_by_month": cfg.organizeByMonth,
            "delete_source": deleteSource,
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

    func loadInspectorImage(for item: MediaItemInfo?, backupDir: String) {
        inspectorLoadTask?.cancel()
        inspectorLoadTask = nil
        guard let item else {
            inspectorLoadKey = nil
            inspectorImage = nil
            return
        }
        let previewURL = item.destName.map { URL(fileURLWithPath: backupDir).appendingPathComponent($0) }
        let thumbURL = thumbStore.urls[item.remotePath]
        let key = "\(item.remotePath)|\(previewURL?.path ?? "")|\(thumbURL?.path ?? "")"
        if inspectorLoadKey == key, inspectorImage != nil { return }
        inspectorLoadKey = key

        // Show cached thumbnail immediately while full-res decodes off MainActor.
        inspectorImage = thumbStore.cachedImage(for: item.remotePath)

        inspectorLoadTask = Task.detached(priority: .userInitiated) { [weak self] in
            var loaded: NSImage?
            if let previewURL {
                loaded = NSImage(contentsOf: previewURL)
            }
            if loaded == nil, let thumbURL {
                loaded = NSImage(contentsOf: thumbURL)
            }
            if Task.isCancelled { return }
            await MainActor.run {
                guard let self, self.inspectorLoadKey == key else { return }
                self.inspectorImage = loaded
            }
        }
    }

    func requestThumbnails(for batch: [MediaItemInfo], cfg: DeviceConfig) {
        lastConfig = cfg
        var addedRemote = false
        var addedLocal = false
        let baseDir = cfg.backupDir.isEmpty ? nil : URL(fileURLWithPath: cfg.backupDir)
        for item in batch {
            if thumbStore.hasThumbnail(for: item.remotePath) {
                continue
            }
            if let baseDir, let dn = item.destName {
                let localURL = baseDir.appendingPathComponent(dn)
                if !requestedThumbs.contains(item.remotePath) {
                    requestedThumbs.insert(item.remotePath)
                    localThumbQueue.append((item, localURL))
                    addedLocal = true
                    continue
                }
            } else if !requestedThumbs.contains(item.remotePath) {
                requestedThumbs.insert(item.remotePath)
                pendingThumbBatch.append(item)
                addedRemote = true
            }
        }
        if addedLocal && localThumbTask == nil {
            pumpLocalThumbnails(cfg: cfg)
        }
        if addedRemote {
            if pendingThumbBatch.count >= 32 {
                flushThumbnailQueue()
            } else if thumbFlushTask == nil {
                thumbFlushTask = Task { [weak self] in
                    try? await Task.sleep(for: .milliseconds(35))
                    self?.flushThumbnailQueue()
                }
            }
        }
    }

    private func pumpLocalThumbnails(cfg: DeviceConfig) {
        guard !localThumbQueue.isEmpty else {
            localThumbTask = nil
            return
        }
        // Take from the back (most recently appeared viewport tiles) up to 48 at a time.
        let count = min(48, localThumbQueue.count)
        let slice = Array(localThumbQueue.suffix(count).reversed())
        localThumbQueue.removeLast(count)

        localThumbTask = Task.detached(priority: .userInitiated) { [weak self] in
            var decoded: [(String, CGImage)] = []
            var fallback: [MediaItemInfo] = []
            await withTaskGroup(of: (MediaItemInfo, CGImage?).self) { group in
                var inFlight = 0
                for (item, url) in slice {
                    if inFlight >= 8, let first = await group.next() {
                        inFlight -= 1
                        if let cg = first.1 {
                            decoded.append((first.0.remotePath, cg))
                        } else {
                            fallback.append(first.0)
                        }
                    }
                    inFlight += 1
                    group.addTask {
                        (item, await Self.decodeLocalThumbnail(url: url))
                    }
                }
                for await pair in group {
                    if let cg = pair.1 {
                        decoded.append((pair.0.remotePath, cg))
                    } else {
                        fallback.append(pair.0)
                    }
                }
            }
            await MainActor.run { [weak self] in
                guard let self else { return }
                if !decoded.isEmpty {
                    let imgs = decoded.map { (rp, cg) -> (String, NSImage) in
                        self.requestedThumbs.remove(rp)
                        return (rp, NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height)))
                    }
                    self.thumbStore.setDirectImages(imgs)
                }
                if !fallback.isEmpty {
                    self.pendingThumbBatch.append(contentsOf: fallback)
                    self.flushThumbnailQueue()
                }
                self.localThumbTask = nil
                self.pumpLocalThumbnails(cfg: cfg)
            }
        }
    }

    nonisolated private static func decodeLocalThumbnail(url: URL) async -> CGImage? {
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        let ext = url.pathExtension.lowercased()
        if ext == "aae" { return nil }
        if ext == "mov" || ext == "mp4" || ext == "m4v" {
            let gen = AVAssetImageGenerator(asset: AVURLAsset(url: url))
            gen.appliesPreferredTrackTransform = true
            gen.maximumSize = CGSize(width: 256, height: 256)
            return (try? await gen.image(at: CMTime(seconds: 0.5, preferredTimescale: 600)))?.image
        }
        let opts: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 256,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let src = CGImageSourceCreateWithURL(url as CFURL, nil),
              let cg = CGImageSourceCreateThumbnailAtIndex(src, 0, opts as CFDictionary) else {
            return nil
        }
        return cg
    }

    private func flushThumbnailQueue() {
        thumbFlushTask?.cancel()
        thumbFlushTask = nil
        guard !pendingThumbBatch.isEmpty, let cfg = lastConfig else { return }
        let chunk = Array(pendingThumbBatch.prefix(40))
        pendingThumbBatch.removeFirst(chunk.count)

        let req: [[Any]] = chunk.map { item in
            let destVal: Any = item.destName ?? NSNull()
            return [item.remotePath, item.size, item.mtimeSecs, destVal]
        }
        var cmd: [String: Any] = [
            "type": "generate_thumbnails",
            "udid": device.udid,
            "backup_dir": cfg.backupDir,
            "items": req,
        ]
        if let mockSourceDir { cmd["mock_source_dir"] = mockSourceDir }
        worker?.send(cmd)

        if !pendingThumbBatch.isEmpty {
            thumbFlushTask = Task { [weak self] in
                try? await Task.sleep(for: .milliseconds(20))
                self?.flushThumbnailQueue()
            }
        }
    }

    private func handle(event: [String: Any]) {
        guard let type = event["type"] as? String else { return }
        switch type {
        case "scan_complete":
            self.isDriveDisconnected = false
            if let data = try? JSONSerialization.data(withJSONObject: event["items"] ?? []),
               var decoded = try? JSONDecoder().decode([MediaItemInfo].self, from: data) {
                for i in decoded.indices where lastRunFailedPaths.contains(decoded[i].remotePath) && decoded[i].status == .pending {
                    decoded[i].status = .failed
                }
                self.items = decoded
            }
            self.personPathsCache.removeAll()
            let total = event["total_files"] as? Int ?? 0
            let pending = event["pending_files"] as? Int ?? 0
            let backed = event["backed_up_files"] as? Int ?? 0
            let archived = event["archived_files"] as? Int ?? 0
            self.totalPendingBytes = (event["total_pending_bytes"] as? NSNumber)?.uint64Value ?? 0
            self.freeSpaceBytes = (event["free_space_bytes"] as? NSNumber)?.uint64Value
            self.dedupSavedBytes = (event["dedup_saved_bytes"] as? NSNumber)?.uint64Value ?? 0
            self.dedupSavedCount = (event["dedup_saved_count"] as? NSNumber)?.uint64Value ?? 0
            if let ts = (event["last_backup_at"] as? NSNumber)?.doubleValue, ts > 0 {
                self.lastBackupAt = Date(timeIntervalSince1970: ts)
            }
            let freeStr = freeSpaceBytes.map { " • \(ByteCountFormatter.string(fromByteCount: Int64($0), countStyle: .file)) free" } ?? ""
            self.statusLine = "\(total) items • \(backed) on phone • \(archived) on disk only • \(pending) pending\(freeStr)"
        case "stage_progress":
            if isCancelling { break }
            let detail = event["detail"] as? String ?? ""
            if let pct = (event["progress"] as? NSNumber)?.doubleValue {
                progressValue = max(progressValue, min(1.0, pct))
            }
            if !detail.isEmpty {
                activityDetail = detail
                statusLine = detail
            }
        case "file_progress":
            if isCancelling { break }
            let name = event["dest_name"] as? String ?? ""
            let rp = event["remote_path"] as? String ?? ""
            let written = (event["bytes_written"] as? NSNumber)?.uint64Value ?? 0
            let total = (event["total_bytes"] as? NSNumber)?.uint64Value ?? 0
            if total > 0 { currentFileSize = total }
            if isVerifying, total > 0 {
                progressValue = min(1.0, Double(written) / Double(total))
                activityDetail = "Verifying \(name) (\(written)/\(total))..."
                statusLine = activityDetail
            } else if isImporting, total > 0 {
                progressValue = max(progressValue, min(1.0, Double(written) / Double(total)))
                let verb = rp.hasPrefix("imported-zip://") ? "Unzipping" : "Importing"
                activityDetail = "\(verb) \(name)..."
                statusLine = activityDetail
            } else {
                let doneBytes = completedBytes + written
                var speedSuffix = ""
                if let started = transferStartedAt {
                    let elapsed = Date().timeIntervalSince(started)
                    if elapsed > 0.25 && doneBytes > 0 {
                        let bps = Double(doneBytes) / elapsed
                        let mbps = bps / (1024 * 1024)
                        if totalPendingBytes > doneBytes && bps > 0 {
                            let remSecs = Int((Double(totalPendingBytes - doneBytes) / bps).rounded())
                            speedSuffix = String(format: " • %.1f MB/s • ~%ds left", mbps, remSecs)
                        } else {
                            speedSuffix = String(format: " • %.1f MB/s", mbps)
                        }
                    }
                }
                if totalPendingBytes > 0 {
                    progressValue = min(1.0, Double(doneBytes) / Double(totalPendingBytes))
                }
                statusLine = "Backing up \(name)\(speedSuffix)"
            }
        case "file_completed":
            if let rp = event["remote_path"] as? String,
               let dn = event["dest_name"] as? String {
                lastRunFailedPaths.remove(rp)
                if let idx = items.firstIndex(where: { $0.remotePath == rp }) {
                    completedBytes += items[idx].size
                    items[idx].status = .backedUp
                    items[idx].destName = dn
                } else {
                    completedBytes += currentFileSize
                }
                currentFileSize = 0
            }
        case "file_failed":
            if let rp = event["remote_path"] as? String {
                lastRunFailedPaths.insert(rp)
                if let idx = items.firstIndex(where: { $0.remotePath == rp }) {
                    items[idx].status = .failed
                }
            }
        case "thumbnail_ready":
            if let rp = event["remote_path"] as? String,
               let tp = event["thumb_path"] as? String {
                thumbStore.urls[rp] = URL(fileURLWithPath: tp)
            }
        case "backup_complete":
            let cancelled = event["cancelled"] as? Bool ?? false
            isRunning = false
            isVerifying = false
            isImporting = false
            isCancelling = false
            isPaused = cancelled
            transferStartedAt = nil
            let copied = event["copied_count"] as? Int ?? 0
            let skipped = event["skipped_count"] as? Int ?? 0
            let failed = event["failed_count"] as? Int ?? 0
            if cancelled {
                statusLine = "Paused (\(copied) copied)"
            } else {
                progressValue = 1.0
                statusLine = "Done: \(copied) copied, \(skipped) skipped, \(failed) failed"
            }
            if let cfg = lastConfig { scan(cfg: cfg) }
        case "verify_complete":
            let cancelled = event["cancelled"] as? Bool ?? false
            isRunning = false
            isVerifying = false
            isImporting = false
            isCancelling = false
            isPaused = false
            transferStartedAt = nil
            if cancelled {
                statusLine = "Verify paused"
            } else {
                progressValue = 1.0
                let ok = event["verified_count"] as? Int ?? 0
                let miss = event["missing_count"] as? Int ?? 0
                let corr = event["corrupted_count"] as? Int ?? 0
                statusLine = "Verified: \(ok) OK, \(miss) missing, \(corr) corrupted"
            }
            if let cfg = lastConfig { scan(cfg: cfg) }
        case "import_complete":
            let cancelled = event["cancelled"] as? Bool ?? false
            isRunning = false
            isVerifying = false
            isImporting = false
            isCancelling = false
            isPaused = false
            activityDetail = ""
            transferStartedAt = nil
            let imp = event["imported_count"] as? Int ?? 0
            let dup = event["deduped_count"] as? Int ?? 0
            let fail = event["failed_count"] as? Int ?? 0
            let del = event["deleted_source_count"] as? Int ?? 0
            let errs = event["errors"] as? [String] ?? []
            if cancelled {
                statusLine = del > 0
                    ? "Import paused (\(imp) imported, \(del) deleted from source)"
                    : "Import paused (\(imp) imported)"
            } else {
                progressValue = 1.0
                var parts = ["Imported \(imp) files", "\(dup) duplicates skipped"]
                if fail > 0 { parts.append("\(fail) failed") }
                if del > 0 { parts.append("\(del) deleted from source") }
                statusLine = parts.joined(separator: " • ")
            }
            if fail > 0 || !errs.isEmpty {
                importAlertTitle = fail > 0 ? "Import Completed with \(fail) Failure(s)" : "Import Notice"
                let preview = errs.prefix(8).joined(separator: "\n")
                let more = errs.count > 8 ? "\n...and \(errs.count - 8) more." : ""
                importAlertMessage = errs.isEmpty
                    ? "\(fail) file(s) failed during import. Source files for failed items were kept."
                    : "\(preview)\(more)"
            }
            if let cfg = lastConfig { scan(cfg: cfg) }
        case "deleted_from_disk":
            if let rp = event["remote_path"] as? String {
                items.removeAll { $0.remotePath == rp }
            }
            selectedItem = nil
            statusLine = "Deleted from disk"
            if let cfg = lastConfig { scan(cfg: cfg) }
        case "deleted_from_device":
            isRunning = false
            progressValue = 1.0
            let deleted = event["deleted_count"] as? Int ?? 0
            let failed = event["failed_count"] as? Int ?? 0
            let freed = (event["freed_bytes"] as? NSNumber)?.int64Value ?? 0
            let freedStr = ByteCountFormatter.string(fromByteCount: freed, countStyle: .file)
            statusLine = "Freed \(freedStr) on phone (\(deleted) removed, \(failed) skipped)"
            if let cfg = lastConfig { scan(cfg: cfg) }
        case "layout_migrated":
            isRunning = false
            let moved = event["moved_count"] as? Int ?? 0
            statusLine = "Migrated \(moved) files safely"
            if let cfg = lastConfig { scan(cfg: cfg) }
        case "drive_disconnected":
            isRunning = false
            isVerifying = false
            isImporting = false
            isCancelling = false
            aiIndexing = false
            isDriveDisconnected = true
            let path = event["backup_dir"] as? String ?? (lastConfig?.backupDir ?? "")
            statusLine = "External drive disconnected (\(URL(fileURLWithPath: path).lastPathComponent))"
        case "ai_status":
            self.aiReady = event["ready"] as? Bool ?? false
            self.aiModelsBytes = (event["models_bytes"] as? NSNumber)?.uint64Value ?? 0
            self.aiDbPackId = event["db_pack_id"] as? String
            self.aiLightReady = event["light_ready"] as? Bool ?? false
            self.aiAccurateReady = event["accurate_ready"] as? Bool ?? false
            self.aiLightBytes = (event["light_bytes"] as? NSNumber)?.uint64Value ?? 0
            self.aiAccurateBytes = (event["accurate_bytes"] as? NSNumber)?.uint64Value ?? 0
            self.aiIndexedCount = event["indexed_count"] as? Int ?? 0
            self.aiTotalCount = event["total_count"] as? Int ?? 0
            self.aiVideoIndexedCount = event["video_indexed_count"] as? Int ?? 0
            self.aiVideoTotalCount = event["video_total_count"] as? Int ?? 0
            self.aiPeopleCount = event["people_count"] as? Int ?? 0
            self.aiDbBytes = (event["ai_db_bytes"] as? NSNumber)?.uint64Value ?? 0
            self.aiIndexing = event["indexing"] as? Bool ?? false
            self.aiDownloading = false
            onAiGlobalEvent?(event)
        case "ai_download_progress":
            let dl = (event["downloaded_bytes"] as? NSNumber)?.doubleValue ?? 0
            let tot = (event["total_bytes"] as? NSNumber)?.doubleValue ?? 0
            let file = event["file"] as? String ?? ""
            self.aiDownloading = true
            self.aiDownloadProgress = tot > 0 ? min(1.0, dl / tot) : 0
            let dlStr = ByteCountFormatter.string(fromByteCount: Int64(dl), countStyle: .file)
            let totStr = ByteCountFormatter.string(fromByteCount: Int64(tot), countStyle: .file)
            self.aiDownloadDetail = tot > 0 ? "Downloading \(file): \(dlStr) / \(totStr)" : "Downloading \(file)..."
            onAiGlobalEvent?(event)
        case "ai_download_complete":
            self.aiDownloading = false
            self.aiDownloadProgress = 1.0
            self.aiDownloadDetail = ""
            self.aiReady = event["ready"] as? Bool ?? false
            self.aiModelsBytes = (event["models_bytes"] as? NSNumber)?.uint64Value ?? 0
            self.aiLightReady = event["light_ready"] as? Bool ?? self.aiLightReady
            self.aiAccurateReady = event["accurate_ready"] as? Bool ?? self.aiAccurateReady
            onAiGlobalEvent?(event)
        case "ai_index_progress":
            self.aiIndexing = true
            self.aiIndexProgressDone = event["indexed"] as? Int ?? 0
            self.aiIndexProgressTotal = event["total"] as? Int ?? 0
        case "ai_index_complete":
            self.aiIndexing = false
            self.aiIndexedCount = event["indexed"] as? Int ?? 0
            self.aiTotalCount = event["total"] as? Int ?? 0
            self.aiVideoIndexedCount = event["video_indexed"] as? Int ?? 0
            self.aiVideoTotalCount = event["video_total"] as? Int ?? 0
            self.aiPeopleCount = event["people_count"] as? Int ?? 0
            self.aiIndexProgressDone = self.aiIndexedCount + self.aiVideoIndexedCount
            self.aiIndexProgressTotal = self.aiTotalCount + self.aiVideoTotalCount
            self.aiDbBytes = (event["ai_db_bytes"] as? NSNumber)?.uint64Value ?? 0
            self.personPathsCache.removeAll()
            let failed = event["failed"] as? Int ?? 0
            let cancelled = event["cancelled"] as? Bool ?? false
            let samples = event["failed_samples"] as? [String] ?? []
            if !cancelled && failed > 0 {
                self.aiUnindexedDismissed = true
                let detail = samples.isEmpty ? "" : " (\(samples.joined(separator: ", ")))"
                let msg = "AI indexing skipped \(failed) unreadable file(s)\(detail)"
                self.aiNoticeMessage = msg
                self.statusLine = msg
            } else if !cancelled && (self.aiIndexedCount < self.aiTotalCount || self.aiVideoIndexedCount < self.aiVideoTotalCount) {
                self.aiUnindexedDismissed = true
                let msg = "Some backed-up items could not be AI indexed."
                self.aiNoticeMessage = msg
                self.statusLine = msg
            }
        case "ai_search_results":
            let q = event["query"] as? String ?? ""
            var map: [String: Double] = [:]
            var tsMap: [String: UInt64] = [:]
            if let arr = event["matches"] as? [[String: Any]] {
                for m in arr {
                    if let rp = m["remote_path"] as? String,
                       let score = (m["score"] as? NSNumber)?.doubleValue {
                        map[rp] = score
                        if let ts = (m["timestamp_ms"] as? NSNumber)?.uint64Value {
                            tsMap[rp] = ts
                        }
                    }
                }
            }
            self.aiSearchQuery = q
            self.aiSearchScores = map
            self.aiSearchTimestamps = tsMap
            self.rebuildFilteredItems()
        case "ai_people_list":
            var parsed: [AiPersonInfo] = []
            if let arr = event["people"] as? [[String: Any]] {
                for p in arr {
                    if let cid = (p["cluster_id"] as? NSNumber)?.int64Value {
                        parsed.append(AiPersonInfo(
                            clusterId: cid,
                            name: p["name"] as? String ?? "",
                            photoCount: p["photo_count"] as? Int ?? 0,
                            coverDestName: p["cover_dest_name"] as? String,
                            coverX: (p["cover_x"] as? NSNumber)?.doubleValue ?? 0,
                            coverY: (p["cover_y"] as? NSNumber)?.doubleValue ?? 0,
                            coverW: (p["cover_w"] as? NSNumber)?.doubleValue ?? 0,
                            coverH: (p["cover_h"] as? NSNumber)?.doubleValue ?? 0
                        ))
                    }
                }
            }
            self.aiPeople = parsed
            self.aiPeopleCount = parsed.count
            if let sel = self.selectedPersonClusterId, !parsed.contains(where: { $0.clusterId == sel }) {
                self.selectedPersonClusterId = nil
                self.personFilterPaths = []
                self.rebuildFilteredItems()
            }
            self.rebuildQuickPeople()
        case "ai_face_avatar_ready":
            if let cid = (event["cluster_id"] as? NSNumber)?.int64Value,
               let path = event["avatar_path"] as? String {
                self.requestedAvatars.remove(cid)
                self.thumbStore.avatarUrls[cid] = URL(fileURLWithPath: path)
            }
        case "ai_person_photos":
            if let cid = (event["cluster_id"] as? NSNumber)?.int64Value,
               let arr = event["remote_paths"] as? [String] {
                let set = Set(arr)
                self.personPathsCache[cid] = set
                if cid == self.loadingPersonClusterId || cid == self.selectedPersonClusterId {
                    self.loadingPersonClusterId = nil
                    self.selectedPersonClusterId = cid
                    self.personFilterPaths = set
                    self.rebuildFilteredItems()
                    self.rebuildQuickPeople()
                }
            }
        case "ai_skipped_list":
            if let arr = event["items"] as? [[String: Any]] {
                self.aiSkippedItems = arr.compactMap { d in
                    guard let h = d["blake3_hex"] as? String,
                          let rp = d["rel_path"] as? String,
                          let reason = d["reason"] as? String else { return nil }
                    return AiSkippedItem(blake3Hex: h, relPath: rp, reason: reason)
                }
            } else {
                self.aiSkippedItems = []
            }
        case "ai_duplicates_list":
            if let groups = event["groups"] as? [[String: Any]] {
                self.aiDuplicateGroups = groups.compactMap { g in
                    guard let items = g["items"] as? [[String: Any]] else { return nil }
                    let parsed = items.compactMap { d -> AiDuplicateItem? in
                        guard let rp = d["remote_path"] as? String,
                              let dn = d["dest_name"] as? String else { return nil }
                        let sz = (d["file_size"] as? NSNumber)?.uint64Value ?? 0
                        let mt = (d["mtime_secs"] as? NSNumber)?.int64Value ?? 0
                        let sim = (d["similarity"] as? NSNumber)?.doubleValue ?? 0
                        return AiDuplicateItem(remotePath: rp, destName: dn, fileSize: sz, mtimeSecs: mt, similarity: sim)
                    }
                    return parsed.count > 1 ? AiDuplicateGroup(items: parsed) : nil
                }
            } else {
                self.aiDuplicateGroups = []
            }
        case "mirror_complete":
            let copied = event["copied_count"] as? Int ?? 0
            let skipped = event["skipped_count"] as? Int ?? 0
            let failed = event["failed_count"] as? Int ?? 0
            self.statusLine = "Mirror done: \(copied) copied, \(skipped) already present, \(failed) failed"
        case "export_complete":
            let exported = event["exported_count"] as? Int ?? 0
            let failed = event["failed_count"] as? Int ?? 0
            self.statusLine = "Exported \(exported) file(s)\(failed > 0 ? " (\(failed) failed)" : "")"
        case "places_list":
            if let arr = event["places"] as? [[String: Any]] {
                self.places = arr.compactMap { d in
                    guard let n = d["name"] as? String else { return nil }
                    let c = d["count"] as? Int ?? 0
                    return PlaceSummary(name: n, count: c)
                }
            }
            if !self.places.isEmpty,
               !self.items.isEmpty,
               !self.items.contains(where: { $0.location != nil }),
               !self.didRescanForPlaces,
               let cfg = self.lastConfig {
                self.didRescanForPlaces = true
                self.scan(cfg: cfg)
            }
        case "error":
            let wasAiBusy = self.aiDownloading || self.aiIndexing
            self.aiDownloading = false
            self.aiIndexing = false
            onAiGlobalEvent?(event)
            let msg = event["message"] as? String ?? "unknown"
            if wasAiBusy {
                self.aiNoticeMessage = "AI error: \(msg)"
                self.statusLine = "AI error: \(msg)"
            }
            if isImporting {
                statusLine = "Warning: \(msg)"
            } else {
                isRunning = false
                isVerifying = false
                activityDetail = ""
                statusLine = "Error: \(msg)"
            }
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
    @Published var alertMessage: String?
    @Published var allowWifi: Bool = UserDefaults.standard.bool(forKey: "allow_wifi") {
        didSet {
            UserDefaults.standard.set(allowWifi, forKey: "allow_wifi")
        }
    }
    @Published var aiEnabled: Bool = UserDefaults.standard.bool(forKey: "ai_search_enabled") {
        didSet {
            UserDefaults.standard.set(aiEnabled, forKey: "ai_search_enabled")
        }
    }
    @Published var aiPromptDismissed: Bool = UserDefaults.standard.bool(forKey: "ai_prompt_dismissed") {
        didSet {
            UserDefaults.standard.set(aiPromptDismissed, forKey: "ai_prompt_dismissed")
        }
    }
    @Published var aiFacesEnabled: Bool = UserDefaults.standard.object(forKey: "ai_faces_enabled") as? Bool ?? true {
        didSet {
            UserDefaults.standard.set(aiFacesEnabled, forKey: "ai_faces_enabled")
        }
    }
    @Published var aiVideosEnabled: Bool = UserDefaults.standard.object(forKey: "ai_videos_enabled") as? Bool ?? true {
        didSet {
            UserDefaults.standard.set(aiVideosEnabled, forKey: "ai_videos_enabled")
        }
    }
    @Published var aiPackId: String = UserDefaults.standard.string(forKey: "ai_pack_id") ?? "light" {
        didSet {
            UserDefaults.standard.set(aiPackId, forKey: "ai_pack_id")
        }
    }
    @Published var aiLightReady: Bool = false
    @Published var aiAccurateReady: Bool = false
    @Published var aiUltraReady: Bool = false
    @Published var aiLightBytes: UInt64 = 0
    @Published var aiAccurateBytes: UInt64 = 0
    @Published var aiUltraBytes: UInt64 = 0
    @Published var pendingPackSwitch: String?
    @Published var aiReady: Bool = false
    @Published var aiModelsBytes: UInt64 = 0
    @Published var aiDownloading: Bool = false
    @Published var aiDownloadProgress: Double = 0
    @Published var aiDownloadDetail: String = ""
    @Published var pendingRemoveUdid: String?
    @Published var pendingSettingsRemoveUdid: String?
    @Published var updateChecking: Bool = false
    @Published var updateAvailable: Bool = false
    @Published var updateLatestVersion: String = ""
    @Published var updateReleaseNotes: String = ""
    @Published var updateAssetName: String = ""
    @Published var updateAssetUrl: String = ""
    @Published var updatePackageType: String = ""
    @Published var updatePackageLabel: String = ""
    @Published var updateHtmlUrl: String = ""
    @Published var updateDownloading: Bool = false
    @Published var updateProgress: Double = 0
    @Published var updateStatusText: String = ""

    private var aiControlWorker: WorkerClient?

    private func ensureAiControlWorker() -> WorkerClient? {
        if let w = aiControlWorker { return w }
        aiControlWorker = WorkerClient(workerURL: workerURL) { [weak self] lineData in
            Task { @MainActor in
                if let obj = try? JSONSerialization.jsonObject(with: lineData) as? [String: Any] {
                    self?.applyGlobalAiEvent(obj)
                }
            }
        }
        return aiControlWorker
    }

    func applyGlobalAiEvent(_ event: [String: Any]) {
        guard let type = event["type"] as? String else { return }
        switch type {
        case "ai_status":
            aiReady = event["ready"] as? Bool ?? false
            aiModelsBytes = (event["models_bytes"] as? NSNumber)?.uint64Value ?? 0
            aiLightReady = event["light_ready"] as? Bool ?? aiLightReady
            aiAccurateReady = event["accurate_ready"] as? Bool ?? aiAccurateReady
            aiUltraReady = event["ultra_ready"] as? Bool ?? aiUltraReady
            aiLightBytes = (event["light_bytes"] as? NSNumber)?.uint64Value ?? aiLightBytes
            aiAccurateBytes = (event["accurate_bytes"] as? NSNumber)?.uint64Value ?? aiAccurateBytes
            aiUltraBytes = (event["ultra_bytes"] as? NSNumber)?.uint64Value ?? aiUltraBytes
            aiDownloading = false
        case "ai_download_progress":
            let dl = (event["downloaded_bytes"] as? NSNumber)?.doubleValue ?? 0
            let tot = (event["total_bytes"] as? NSNumber)?.doubleValue ?? 0
            let file = event["file"] as? String ?? ""
            aiDownloading = true
            aiDownloadProgress = tot > 0 ? min(1.0, dl / tot) : 0
            let dlStr = ByteCountFormatter.string(fromByteCount: Int64(dl), countStyle: .file)
            let totStr = ByteCountFormatter.string(fromByteCount: Int64(tot), countStyle: .file)
            aiDownloadDetail = tot > 0 ? "Downloading \(file): \(dlStr) / \(totStr)" : "Downloading \(file)..."
        case "ai_download_complete":
            aiDownloading = false
            aiDownloadProgress = 1.0
            aiDownloadDetail = ""
            aiReady = event["ready"] as? Bool ?? false
            aiModelsBytes = (event["models_bytes"] as? NSNumber)?.uint64Value ?? 0
            aiLightReady = event["light_ready"] as? Bool ?? aiLightReady
            aiAccurateReady = event["accurate_ready"] as? Bool ?? aiAccurateReady
            for sess in sessions.values {
                sess.aiReady = aiReady
                sess.aiModelsBytes = aiModelsBytes
                sess.aiLightReady = aiLightReady
                sess.aiAccurateReady = aiAccurateReady
            }
        case "error":
            aiDownloading = false
            updateChecking = false
            updateDownloading = false
            if let msg = event["message"] as? String, !msg.isEmpty {
                updateStatusText = msg
                alertMessage = msg
            }
        case "update_status":
            updateChecking = false
            updateAvailable = event["update_available"] as? Bool ?? false
            updateLatestVersion = event["latest_version"] as? String ?? ""
            updateReleaseNotes = event["release_notes"] as? String ?? ""
            updateAssetName = event["asset_name"] as? String ?? ""
            updateAssetUrl = event["asset_url"] as? String ?? ""
            updatePackageType = event["package_type"] as? String ?? ""
            updatePackageLabel = event["package_label"] as? String ?? ""
            updateHtmlUrl = event["html_url"] as? String ?? ""
            if updateAvailable {
                updateStatusText = "Update available: v\(updateLatestVersion) (\(updatePackageLabel))"
            } else if !updateLatestVersion.isEmpty {
                updateStatusText = "Up to date (v\(updateLatestVersion))"
            }
        case "update_progress":
            let dl = (event["downloaded_bytes"] as? NSNumber)?.doubleValue ?? 0
            let tot = (event["total_bytes"] as? NSNumber)?.doubleValue ?? 0
            updateDownloading = true
            updateProgress = tot > 0 ? min(1.0, dl / tot) : 0
            let dlStr = ByteCountFormatter.string(fromByteCount: Int64(dl), countStyle: .file)
            let totStr = ByteCountFormatter.string(fromByteCount: Int64(tot), countStyle: .file)
            updateStatusText = tot > 0 ? "Downloading update: \(dlStr) / \(totStr)" : "Downloading update..."
        case "update_ready_to_relaunch":
            updateDownloading = false
            updateProgress = 1.0
            updateStatusText = event["message"] as? String ?? "Update installed."
            if let path = event["relaunch_path"] as? String, !path.isEmpty {
                let p = Process()
                p.executableURL = URL(fileURLWithPath: "/usr/bin/open")
                p.arguments = ["-n", path]
                try? p.run()
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) {
                    NSApp.terminate(nil)
                }
            }
        default:
            break
        }
    }

    func checkForUpdates() {
        let cur = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.5.1"
        updateChecking = true
        updateStatusText = "Checking GitHub Releases..."
        var cmd: [String: Any] = [
            "type": "check_update",
            "current_version": cur,
            "flavor": "macos"
        ]
        if let exe = Bundle.main.executablePath {
            cmd["current_exe"] = exe
        }
        ensureAiControlWorker()?.send(cmd)
    }

    func installUpdate() {
        guard !updateAssetUrl.isEmpty, !updateAssetName.isEmpty else { return }
        updateDownloading = true
        updateProgress = 0
        updateStatusText = "Starting update download..."
        var cmd: [String: Any] = [
            "type": "install_update",
            "asset_url": updateAssetUrl,
            "asset_name": updateAssetName,
            "package_type": updatePackageType
        ]
        if let exe = Bundle.main.executablePath {
            cmd["current_exe"] = exe
        }
        ensureAiControlWorker()?.send(cmd)
    }

    func refreshAiStatus(udid: String?) {
        if let udid, let sess = sessions[udid], let cfg = configs[udid] {
            sess.refreshAiStatus(cfg: cfg, packId: aiPackId)
        } else {
            ensureAiControlWorker()?.send(["type": "ai_status", "udid": "global", "pack_id": aiPackId])
        }
    }

    func requestPackSwitch(to newPack: String, activeUdid: String?) {
        guard newPack != aiPackId else { return }
        if let udid = activeUdid,
           let sess = sessions[udid],
           (sess.aiIndexedCount > 0 || sess.aiDbBytes > 0),
           let existingPack = sess.aiDbPackId,
           existingPack != newPack {
            pendingPackSwitch = newPack
            return
        }
        applyPackSwitch(to: newPack, activeUdid: activeUdid, clearFolderIndex: false)
    }

    func confirmPackSwitch(activeUdid: String?) {
        guard let target = pendingPackSwitch else { return }
        pendingPackSwitch = nil
        applyPackSwitch(to: target, activeUdid: activeUdid, clearFolderIndex: true)
    }

    private func applyPackSwitch(to newPack: String, activeUdid: String?, clearFolderIndex: Bool) {
        aiPackId = newPack
        let packReady = newPack == "ultra" ? aiUltraReady : (newPack == "accurate" ? aiAccurateReady : aiLightReady)
        aiReady = packReady
        if let udid = activeUdid, let sess = sessions[udid], let cfg = configs[udid] {
            if clearFolderIndex && !cfg.backupDir.isEmpty {
                sess.clearAiIndex(cfg: cfg)
            }
            if aiEnabled && !packReady {
                sess.downloadAiModels(cfg: cfg, packId: newPack)
            } else {
                sess.refreshAiStatus(cfg: cfg, packId: newPack)
            }
        } else if aiEnabled && !packReady {
            aiDownloading = true
            aiDownloadProgress = 0
            aiDownloadDetail = "Starting download..."
            ensureAiControlWorker()?.send(["type": "ai_download_models", "udid": "global", "pack_id": newPack])
        } else {
            ensureAiControlWorker()?.send(["type": "ai_status", "udid": "global", "pack_id": newPack])
        }
    }

    func deleteUnusedPack(_ packId: String, activeUdid: String?) {
        if let udid = activeUdid, let sess = sessions[udid] {
            sess.deleteAiModels(cfg: configs[udid], packId: packId)
        } else {
            ensureAiControlWorker()?.send(["type": "ai_delete_models", "udid": "global", "pack_id": packId])
        }
    }

    func setAiEnabled(_ enabled: Bool, activeUdid: String?) {
        aiEnabled = enabled
        if enabled {
            aiPromptDismissed = false
            let packReady = aiPackId == "ultra" ? aiUltraReady : (aiPackId == "accurate" ? aiAccurateReady : aiLightReady)
            if let udid = activeUdid, let sess = sessions[udid] {
                if !packReady {
                    sess.downloadAiModels(cfg: configs[udid], packId: aiPackId)
                } else {
                    sess.refreshAiStatus(cfg: configs[udid] ?? DeviceConfig(backupDir: ""), packId: aiPackId)
                }
            } else if !packReady {
                aiDownloading = true
                aiDownloadProgress = 0
                aiDownloadDetail = "Starting download..."
                ensureAiControlWorker()?.send(["type": "ai_download_models", "udid": "global", "pack_id": aiPackId])
            }
        } else {
            for sess in sessions.values {
                sess.pauseAiIndex()
                sess.clearAiSearch()
            }
        }
        for sess in sessions.values {
            sess.rebuildFilteredItems()
        }
    }

    func deleteAiModels(activeUdid: String?) {
        aiEnabled = false
        aiPromptDismissed = true
        for sess in sessions.values {
            sess.pauseAiIndex()
            sess.clearAiSearch()
        }
        if let udid = activeUdid, let sess = sessions[udid] {
            sess.deleteAiModels(cfg: configs[udid])
        } else {
            ensureAiControlWorker()?.send(["type": "ai_delete_models", "udid": "global"])
        }
        aiReady = false
        aiModelsBytes = 0
        aiLightReady = false
        aiAccurateReady = false
        aiLightBytes = 0
        aiAccurateBytes = 0
        aiDownloading = false
        aiDownloadDetail = ""
    }

    let demoMode: Bool
    let workerURL: URL

    init(demoMode: Bool) {
        self.demoMode = demoMode
        self.workerURL = Self.resolveWorkerURL()
        self.configs = Self.loadConfigs()

        if demoMode {
            let demoSrc = Self.prepareDemoData(workerURL: workerURL, configs: &configs)
            let d1 = ConnectedDevice(udid: "00008140-001A2B3C4D5E0001", deviceId: 1, name: "Vasu's iPhone 16 Pro", deviceClass: "iPhone")
            let d2 = ConnectedDevice(udid: "00008130-009F8E7D6C5B0002", deviceId: 2, name: "Vasu's iPad 8", deviceClass: "iPad")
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
        let errPipe = Pipe()
        lockProc.standardError = errPipe
        try? lockProc.run()
        lockProc.waitUntilExit()
        guard lockProc.terminationStatus == 0 else {
            let msg = String(data: errPipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            alertMessage = (msg?.isEmpty == false ? msg! : "Folder is already locked to a different device.")
            return nil
        }

        var cfg = configs[udid] ?? DeviceConfig(backupDir: url.path)
        cfg.backupDir = url.path
        if let dev = devices.first(where: { $0.udid == udid }) {
            cfg.deviceName = dev.name
            cfg.deviceClass = dev.deviceClass
            cfg.platform = dev.platform
        }
        configs[udid] = cfg
        saveConfigs()
        return url.path
    }

    func removeBackupFolder(for udid: String) {
        configs.removeValue(forKey: udid)
        saveConfigs()
        if let dev = devices.first(where: { $0.udid == udid }), dev.connection != "offline" {
            sessions[udid] = DeviceSession(device: dev, workerURL: workerURL)
        } else {
            sessions.removeValue(forKey: udid)
            devices.removeAll { $0.udid == udid }
            if selectedDeviceId == udid {
                selectedDeviceId = devices.first?.udid
            }
            if settingsDeviceId == udid {
                settingsDeviceId = selectedDeviceId
            }
        }
    }

    @discardableResult
    func addExistingBackupFolder() -> String? {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = false
        panel.prompt = "Add Backup Folder"
        guard panel.runModal() == .OK, let url = panel.url else { return nil }

        let newUdidFile = url.appendingPathComponent(".uphotobackup/udid")
        let legacyUdidFile = url.appendingPathComponent(".iphone-backup/udid")
        let rawUdid = (try? String(contentsOf: newUdidFile, encoding: .utf8))
            ?? (try? String(contentsOf: legacyUdidFile, encoding: .utf8))
        guard let rawUdid else {
            alertMessage = "Selected folder is not an existing backup folder (.uphotobackup/udid not found). Plug in a device and click Choose Backup Folder instead."
            return nil
        }
        let udid = rawUdid.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !udid.isEmpty, !udid.contains("/"), !udid.contains("\\") else {
            alertMessage = "Invalid UDID inside .uphotobackup/udid."
            return nil
        }

        let isAndroid = udid.hasPrefix("android:")
        let existingLive = devices.first(where: { $0.udid == udid })
        var cfg = configs[udid] ?? DeviceConfig(backupDir: url.path)
        cfg.backupDir = url.path
        cfg.deviceName = existingLive?.name ?? (cfg.deviceName ?? url.lastPathComponent)
        cfg.deviceClass = existingLive?.deviceClass ?? (cfg.deviceClass ?? (isAndroid ? "Android" : "iPhone"))
        cfg.platform = existingLive?.platform ?? (cfg.platform ?? (isAndroid ? "android" : "ios"))
        configs[udid] = cfg
        saveConfigs()

        if existingLive == nil {
            let offlineDev = ConnectedDevice(
                udid: udid,
                deviceId: 0,
                name: cfg.deviceName ?? url.lastPathComponent,
                deviceClass: cfg.deviceClass ?? (isAndroid ? "Android" : "iPhone"),
                connection: "offline",
                platform: cfg.platform
            )
            devices.append(offlineDev)
            let sess = DeviceSession(device: offlineDev, workerURL: workerURL)
            sessions[udid] = sess
            sess.scan(cfg: cfg)
        } else if let sess = sessions[udid] {
            sess.scan(cfg: cfg)
        }
        selectedDeviceId = udid
        settingsDeviceId = udid
        return udid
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
            let wifi = self.allowWifi
            let liveList = await Task.detached(priority: .utility) { [workerURL] () -> [ConnectedDevice] in
                let proc = Process()
                proc.executableURL = workerURL
                proc.arguments = wifi ? ["--list-devices", "--allow-wifi"] : ["--list-devices"]
                let pipe = Pipe()
                proc.standardOutput = pipe
                guard (try? proc.run()) != nil else { return [] }
                proc.waitUntilExit()
                let data = pipe.fileHandleForReading.readDataToEndOfFile()
                return (try? JSONDecoder().decode([ConnectedDevice].self, from: data)) ?? []
            }.value

            var configDirty = false
            for dev in liveList {
                if var cfg = configs[dev.udid],
                   cfg.deviceName != dev.name || cfg.deviceClass != dev.deviceClass || cfg.platform != dev.platform {
                    cfg.deviceName = dev.name
                    cfg.deviceClass = dev.deviceClass
                    cfg.platform = dev.platform
                    configs[dev.udid] = cfg
                    configDirty = true
                }
            }
            if configDirty { saveConfigs() }

            let liveUdids = Set(liveList.map(\.udid))
            var merged = liveList
            for (udid, cfg) in configs where !cfg.backupDir.isEmpty && !liveUdids.contains(udid) {
                let fallbackName = URL(fileURLWithPath: cfg.backupDir).lastPathComponent
                merged.append(ConnectedDevice(
                    udid: udid,
                    deviceId: 0,
                    name: cfg.deviceName ?? fallbackName,
                    deviceClass: cfg.deviceClass ?? (udid.hasPrefix("android:") ? "Android" : "iPhone"),
                    connection: "offline",
                    platform: cfg.platform
                ))
            }

            let mergedUdids = Set(merged.map(\.udid))
            let staleUdids = sessions.keys.filter { !mergedUdids.contains($0) && !(sessions[$0]?.isRunning ?? false) }
            for udid in staleUdids {
                sessions.removeValue(forKey: udid)
            }
            self.devices = merged
            for dev in merged {
                if let existing = sessions[dev.udid] {
                    // Refresh session if connection state changed (e.g., offline -> plugged in).
                    if existing.device.connection != dev.connection && !existing.isRunning {
                        let s = DeviceSession(device: dev, workerURL: workerURL)
                        s.onAiGlobalEvent = { [weak self] ev in self?.applyGlobalAiEvent(ev) }
                        sessions[dev.udid] = s
                        if let cfg = configs[dev.udid] {
                            s.scan(cfg: cfg)
                            if dev.connection != "offline" && cfg.autoBackup { s.startBackup(cfg: cfg) }
                        }
                    } else if existing.isDriveDisconnected,
                              let cfg = configs[dev.udid],
                              FileManager.default.fileExists(atPath: cfg.backupDir) {
                        existing.scan(cfg: cfg)
                    }
                } else {
                    let s = DeviceSession(device: dev, workerURL: workerURL)
                    s.onAiGlobalEvent = { [weak self] ev in self?.applyGlobalAiEvent(ev) }
                    sessions[dev.udid] = s
                    if let cfg = configs[dev.udid] {
                        s.scan(cfg: cfg)
                        if dev.connection != "offline" && cfg.autoBackup { s.startBackup(cfg: cfg) }
                    }
                }
            }
            if let sel = selectedDeviceId, !mergedUdids.contains(sel) {
                selectedDeviceId = merged.first?.udid
            } else if selectedDeviceId == nil {
                selectedDeviceId = merged.first?.udid
            }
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
        let cwd = FileManager.default.currentDirectoryPath
        for candidate in [
            "\(cwd)/target/release/backup-worker",
            "\(cwd)/target/debug/backup-worker",
            "/usr/local/bin/backup-worker"
        ] where FileManager.default.isExecutableFile(atPath: candidate) {
            return URL(fileURLWithPath: candidate)
        }
        return URL(fileURLWithPath: "backup-worker")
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
