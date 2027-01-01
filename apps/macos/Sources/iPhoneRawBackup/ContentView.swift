import SwiftUI
import AppKit
import UniformTypeIdentifiers
@preconcurrency import QuickLookUI

private final class QuickLookCoordinator: NSObject, QLPreviewPanelDataSource, @unchecked Sendable {
    static let shared = QuickLookCoordinator()
    private let lock = NSLock()
    private var previewURL: URL?

    @MainActor
    func preview(url: URL) {
        lock.lock()
        previewURL = url
        lock.unlock()
        guard let panel = QLPreviewPanel.shared() else { return }
        panel.dataSource = self
        panel.reloadData()
        panel.makeKeyAndOrderFront(nil)
    }

    nonisolated func numberOfPreviewItems(in panel: QLPreviewPanel!) -> Int {
        lock.lock()
        defer { lock.unlock() }
        return previewURL == nil ? 0 : 1
    }

    nonisolated func previewPanel(_ panel: QLPreviewPanel!, previewItemAt index: Int) -> (any QLPreviewItem)! {
        lock.lock()
        defer { lock.unlock() }
        return previewURL as NSURL?
    }
}

struct ContentView: View {
    @ObservedObject var store: AppStore
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        NavigationSplitView {
            List(selection: $store.selectedDeviceId) {
                Section("Devices") {
                    if store.devices.isEmpty {
                        Label("No Devices Connected", systemImage: "iphone.slash")
                            .foregroundStyle(.secondary)
                    } else {
                        ForEach(store.devices) { dev in
                            HStack(alignment: .center, spacing: 8) {
                                Image(systemName: dev.symbolName)
                                    .foregroundStyle(.secondary)
                                    .frame(width: 18)
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(dev.name)
                                        .font(.body)
                                        .lineLimit(2)
                                        .truncationMode(.tail)
                                    HStack(spacing: 4) {
                                        if dev.connection == "wifi" {
                                            Image(systemName: "wifi")
                                            Text("Wi-Fi")
                                        } else if dev.connection == "offline" {
                                            Text("Offline")
                                        } else {
                                            Text("USB")
                                        }
                                        if let dir = store.configs[dev.udid]?.backupDir, !dir.isEmpty {
                                            Text("• \(URL(fileURLWithPath: dir).lastPathComponent)")
                                                .lineLimit(1)
                                                .truncationMode(.middle)
                                        }
                                    }
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                                }
                            }
                            .padding(.vertical, 2)
                            .help(dev.name)
                            .tag(dev.udid)
                            .contextMenu {
                                if store.configs[dev.udid] != nil {
                                    Button("Remove Backup Folder from List", role: .destructive) {
                                        store.pendingRemoveUdid = dev.udid
                                    }
                                }
                            }
                        }
                    }
                }
            }
            .navigationSplitViewColumnWidth(min: 220, ideal: 252, max: 320)
            .safeAreaInset(edge: .bottom) {
                VStack(spacing: 6) {
                    Button {
                        store.addExistingBackupFolder()
                    } label: {
                        Label("Add Backup Folder...", systemImage: "folder.badge.plus")
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 8)
                    }
                    .buttonStyle(.borderless)
                    .glassEffect(.regular.interactive(), in: .capsule)

                    SettingsLink {
                        Label("Settings", systemImage: "gearshape")
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 8)
                    }
                    .buttonStyle(.borderless)
                    .glassEffect(.regular.interactive(), in: .capsule)
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 10)
            }
        } detail: {
            if let udid = store.selectedDeviceId,
               let dev = store.devices.first(where: { $0.udid == udid }) {
                if let cfg = store.configs[udid],
                   let session = store.sessions[udid] {
                    DeviceDetailView(store: store, session: session, cfg: cfg)
                } else {
                    ContentUnavailableView {
                        Label("No Backup Folder Locked", systemImage: "folder.badge.plus")
                    } description: {
                        Text("\(dev.name) requires one dedicated folder locked by its hardware UDID.")
                    } actions: {
                        Button("Choose Backup Folder") {
                            if store.pickFolder(for: dev.udid) != nil,
                               let updated = store.configs[dev.udid] {
                                store.sessions[dev.udid]?.scan(cfg: updated)
                            }
                        }
                        .buttonStyle(.borderedProminent)
                    }
                }
            } else {
                ContentUnavailableView {
                    Label("No Device or Backup Selected", systemImage: "iphone.and.ipad")
                } description: {
                    Text("Select a saved backup folder from the sidebar to import folders/.zip archives offline, or plug in an iPhone, iPad, or Android phone via USB.")
                } actions: {
                    Button("Add Backup Folder...") {
                        store.addExistingBackupFolder()
                    }
                    .buttonStyle(.borderedProminent)
                }
            }
        }
        .onAppear {
            if CommandLine.arguments.contains("--open-settings") {
                openSettings()
            }
        }
        .alert("Remove Backup Folder from List?", isPresented: Binding(
            get: { store.pendingRemoveUdid != nil },
            set: { if !$0 { store.pendingRemoveUdid = nil } }
        )) {
            Button("Remove from List", role: .destructive) {
                if let target = store.pendingRemoveUdid {
                    store.removeBackupFolder(for: target)
                    store.pendingRemoveUdid = nil
                }
            }
            Button("Cancel", role: .cancel) {
                store.pendingRemoveUdid = nil
            }
        } message: {
            Text("Removes this folder from the list only. Your files stay on disk and you can add it back anytime.")
        }
        .alert("Folder Lock Error", isPresented: Binding(
            get: { store.alertMessage != nil },
            set: { if !$0 { store.alertMessage = nil } }
        )) {
            Button("OK", role: .cancel) { store.alertMessage = nil }
        } message: {
            Text(store.alertMessage ?? "")
        }
    }
}

struct DeviceDetailView: View {
    @ObservedObject var store: AppStore
    @ObservedObject var session: DeviceSession
    let cfg: DeviceConfig

    private let columns = [GridItem(.adaptive(minimum: 136, maximum: 176), spacing: 8)]

    private var failedCount: Int {
        session.items.filter { $0.status == .failed }.count
    }

    private var backedUpItemsOnDevice: [MediaItemInfo] {
        session.items.filter { $0.status == .backedUp && !$0.isAae }
    }

    private var filteredItems: [MediaItemInfo] {
        let query = session.searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        let useAi = store.aiEnabled && query.count >= 2 && session.aiSearchQuery == query && !session.aiSearchScores.isEmpty
        let matches = session.items.filter { item in
            let matchesFilter: Bool = switch session.filter {
            case .all: !item.isAae
            case .pending: !item.isAae && item.status == .pending
            case .backedUp: !item.isAae && item.status == .backedUp
            case .archived: !item.isAae && item.status == .archived
            case .failed: item.status == .failed
            case .aae: item.isAae
            }
            guard matchesFilter else { return false }
            if session.selectedPersonClusterId != nil && !session.personFilterPaths.contains(item.remotePath) {
                return false
            }
            if query.isEmpty { return true }
            if item.fileName.localizedCaseInsensitiveContains(query) { return true }
            return useAi && session.aiSearchScores[item.remotePath] != nil
        }
        if useAi {
            return matches.sorted { a, b in
                let aName = a.fileName.localizedCaseInsensitiveContains(query) ? 10.0 : 0.0
                let bName = b.fileName.localizedCaseInsensitiveContains(query) ? 10.0 : 0.0
                let aScore = aName + (session.aiSearchScores[a.remotePath] ?? 0)
                let bScore = bName + (session.aiSearchScores[b.remotePath] ?? 0)
                return aScore > bScore
            }
        }
        return matches
    }

    private var unindexedAiCount: Int {
        let p = max(0, session.aiTotalCount - session.aiIndexedCount)
        let v = store.aiVideosEnabled ? max(0, session.aiVideoTotalCount - session.aiVideoIndexedCount) : 0
        return p + v
    }

    private func formatTimestampMs(_ ms: UInt64) -> String {
        let secs = Int(ms / 1000)
        return String(format: "%d:%02d", secs / 60, secs % 60)
    }

    var body: some View {
        Group {
            if filteredItems.isEmpty {
                Group {
                    if session.isRunning && session.items.isEmpty {
                        if session.isImporting {
                            ContentUnavailableView {
                                Label("Importing Folders & .zip Archives", systemImage: "folder.badge.plus")
                            } description: {
                                Text("Scanning local files, recovering EXIF dates, checking BLAKE3 hashes for duplicates, and copying to your backup folder.")
                            }
                        } else if session.isVerifying {
                            ContentUnavailableView {
                                Label("Verifying BLAKE3 Hashes", systemImage: "checkmark.shield")
                            } description: {
                                Text("Checking local backup files against index.db.")
                            }
                        } else {
                            ContentUnavailableView {
                                Label("Backing Up \(session.device.name)", systemImage: "arrow.down.circle")
                            } description: {
                                Text("Originals are being transferred and hashed with BLAKE3.")
                            }
                        }
                    } else if session.isDriveDisconnected {
                        ContentUnavailableView(
                            "External Drive Disconnected",
                            systemImage: "externaldrive.badge.xmark",
                            description: Text("Connect the drive containing \(cfg.backupDir), then click Scan.")
                        )
                    } else if session.items.isEmpty {
                        ContentUnavailableView(
                            "Ready to Scan",
                            systemImage: session.device.symbolName,
                            description: Text("Click Scan to load photos from \(session.device.name).")
                        )
                    } else if !session.searchText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        let qTrim = session.searchText.trimmingCharacters(in: .whitespacesAndNewlines)
                        if store.aiEnabled && (session.aiIndexedCount + session.aiVideoIndexedCount) == 0 && !session.aiIndexing {
                            ContentUnavailableView {
                                Label("No AI Index Yet", systemImage: "sparkles")
                            } description: {
                                Text(store.aiReady
                                    ? "Index your backed-up photos to search by scene, people, or objects."
                                    : "Download AI models in Settings to enable semantic search.")
                            } actions: {
                                if store.aiReady {
                                    Button("Index Photos Now") {
                                        session.startAiIndex(cfg: cfg, indexFaces: store.aiFacesEnabled, indexVideos: store.aiVideosEnabled)
                                    }
                                    .buttonStyle(.borderedProminent)
                                }
                            }
                        } else {
                            ContentUnavailableView(
                                "No Matches",
                                systemImage: "magnifyingglass",
                                description: Text(session.filter == .pending && store.aiEnabled
                                    ? "No items match \"\(qTrim)\". AI search applies to backed-up or on-disk files only."
                                    : "No photos or videos match \"\(qTrim)\".")
                            )
                        }
                    } else {
                        ContentUnavailableView(
                            "All Caught Up",
                            systemImage: "checkmark.circle",
                            description: Text("No items match this filter.")
                        )
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if session.viewMode == .table {
                Table(filteredItems, selection: $session.selectedIds) {
                    TableColumn("Name") { item in
                        HStack(spacing: 8) {
                            if let nsImg = session.cachedThumbnail(for: session.thumbnails[item.remotePath]) {
                                Image(nsImage: nsImg)
                                    .resizable()
                                    .scaledToFill()
                                    .frame(width: 24, height: 24)
                                    .clipShape(RoundedRectangle(cornerRadius: 4))
                            } else {
                                Image(systemName: "photo")
                                    .frame(width: 24, height: 24)
                                    .foregroundStyle(.secondary)
                            }
                            Text(item.fileName)
                        }
                        .onAppear {
                            session.requestThumbnails(for: [item], cfg: cfg)
                        }
                    }
                    TableColumn("Type") { item in
                        Text(URL(fileURLWithPath: item.fileName).pathExtension.uppercased())
                            .foregroundStyle(.secondary)
                    }
                    .width(64)
                    TableColumn("Size") { item in
                        Text(ByteCountFormatter.string(fromByteCount: Int64(item.size), countStyle: .file))
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                    }
                    .width(88)
                    TableColumn("Status") { item in
                        Text(item.status.label)
                            .foregroundStyle(statusTextColor(item.status))
                    }
                    .width(100)
                }
                .alternatingRowBackgrounds(.disabled)
                .scrollContentBackground(.hidden)
                .onChange(of: session.selectedIds) { _, newSet in
                    session.selectedItem = filteredItems.first { newSet.contains($0.id) }
                }
            } else {
                ScrollView {
                    LazyVGrid(columns: columns, spacing: 8) {
                        ForEach(filteredItems) { item in
                            PhotoTileView(
                                item: item,
                                nsImage: session.cachedThumbnail(for: session.thumbnails[item.remotePath]),
                                isSelected: session.selectedIds.contains(item.id) || session.selectedItem?.id == item.id
                            )
                            .onAppear {
                                session.requestThumbnails(for: [item], cfg: cfg)
                            }
                            .onTapGesture(count: 2) {
                                session.selectedItem = item
                                session.selectedIds = [item.id]
                                previewItem(item)
                            }
                            .onTapGesture {
                                if NSEvent.modifierFlags.contains(.command) {
                                    if session.selectedIds.contains(item.id) {
                                        session.selectedIds.remove(item.id)
                                    } else {
                                        session.selectedIds.insert(item.id)
                                    }
                                    session.selectedItem = session.selectedIds.first.flatMap { id in
                                        filteredItems.first { $0.id == id }
                                    }
                                } else if session.selectedIds == [item.id] {
                                    session.selectedIds.removeAll()
                                    session.selectedItem = nil
                                } else {
                                    session.selectedIds = [item.id]
                                    session.selectedItem = item
                                }
                            }
                        }
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .safeAreaInset(edge: .top, spacing: 0) {
            VStack(spacing: 6) {
                GlassEffectContainer(spacing: 10) {
                    HStack(spacing: 10) {
                        HStack(spacing: 2) {
                            ForEach(FilterMode.allCases.filter { !session.device.isAndroid || $0 != .aae }) { mode in
                                let isActive = session.filter == mode
                                Button {
                                    withAnimation(.easeInOut(duration: 0.16)) {
                                        session.filter = mode
                                    }
                                } label: {
                                    Text(mode.rawValue)
                                        .font(.subheadline.weight(isActive ? .semibold : .regular))
                                        .foregroundStyle(isActive ? Color.white : Color.primary)
                                        .padding(.horizontal, 12)
                                        .padding(.vertical, 5)
                                        .background {
                                            if isActive {
                                                Capsule().fill(Color.accentColor)
                                            }
                                        }
                                        .contentShape(Capsule())
                                }
                                .buttonStyle(.plain)
                            }
                        }
                        .padding(3)
                        .glassEffect(.regular, in: .capsule)

                        Spacer()

                        HStack(spacing: 2) {
                            ForEach([
                                (ViewMode.grid, "square.grid.2x2", "Grid View"),
                                (ViewMode.table, "list.bullet", "Table View")
                            ], id: \.0) { mode, icon, helpText in
                                let isActive = session.viewMode == mode
                                Button {
                                    withAnimation(.easeInOut(duration: 0.16)) {
                                        session.viewMode = mode
                                    }
                                } label: {
                                    Image(systemName: icon)
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(isActive ? Color.white : Color.primary)
                                        .frame(width: 32, height: 26)
                                        .background {
                                            if isActive {
                                                Capsule().fill(Color.accentColor)
                                            }
                                        }
                                        .contentShape(Capsule())
                                }
                                .buttonStyle(.plain)
                                .help(helpText)
                            }
                        }
                        .padding(3)
                        .glassEffect(.regular, in: .capsule)
                    }
                }

                if store.aiEnabled && !session.aiPeople.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            Button {
                                session.selectPerson(nil, cfg: cfg)
                            } label: {
                                Label("All People", systemImage: "person.2")
                                    .font(.caption.weight(session.selectedPersonClusterId == nil ? .semibold : .regular))
                                    .foregroundStyle(session.selectedPersonClusterId == nil ? Color.white : Color.primary)
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 4)
                                    .background(session.selectedPersonClusterId == nil ? Color.accentColor : Color.secondary.opacity(0.18), in: .capsule)
                            }
                            .buttonStyle(.plain)

                            ForEach(session.aiPeople) { person in
                                let active = session.selectedPersonClusterId == person.clusterId
                                Button {
                                    session.selectPerson(active ? nil : person.clusterId, cfg: cfg)
                                } label: {
                                    Text("\(person.displayName) (\(person.photoCount))")
                                        .font(.caption.weight(active ? .semibold : .regular))
                                        .foregroundStyle(active ? Color.white : Color.primary)
                                        .padding(.horizontal, 10)
                                        .padding(.vertical, 4)
                                        .background(active ? Color.accentColor : Color.secondary.opacity(0.18), in: .capsule)
                                }
                                .buttonStyle(.plain)
                                .contextMenu {
                                    Button("Rename...") {
                                        session.renamePersonDraft = person.name
                                        session.renamingPerson = person
                                    }
                                    if session.aiPeople.count > 1 {
                                        Menu("Merge Into...") {
                                            ForEach(session.aiPeople.filter { $0.clusterId != person.clusterId }) { target in
                                                Button(target.displayName) {
                                                    session.mergePeople(sourceClusterId: person.clusterId, targetClusterId: target.clusterId, cfg: cfg)
                                                }
                                            }
                                        }
                                    }
                                    Button("Hide Person", role: .destructive) {
                                        session.hidePerson(clusterId: person.clusterId, cfg: cfg)
                                    }
                                }
                            }

                            if let selId = session.selectedPersonClusterId,
                               let selPerson = session.aiPeople.first(where: { $0.clusterId == selId }) {
                                Button("Rename") {
                                    session.renamePersonDraft = selPerson.name
                                    session.renamingPerson = selPerson
                                }
                                .controlSize(.mini)
                                if session.aiPeople.count > 1 {
                                    Menu("Merge...") {
                                        ForEach(session.aiPeople.filter { $0.clusterId != selId }) { target in
                                            Button(target.displayName) {
                                                session.mergePeople(sourceClusterId: selId, targetClusterId: target.clusterId, cfg: cfg)
                                            }
                                        }
                                    }
                                    .controlSize(.mini)
                                }
                                Button("Hide", role: .destructive) {
                                    session.hidePerson(clusterId: selId, cfg: cfg)
                                }
                                .controlSize(.mini)
                            }
                        }
                        .padding(.horizontal, 2)
                    }
                }

                if store.aiDownloading || session.aiDownloading {
                    let frac = store.aiDownloading ? store.aiDownloadProgress : session.aiDownloadProgress
                    let msg = !store.aiDownloadDetail.isEmpty ? store.aiDownloadDetail : session.aiDownloadDetail
                    HStack(spacing: 10) {
                        ProgressView(value: frac)
                            .tint(.accentColor)
                        Text(msg.isEmpty ? "Downloading AI models..." : msg)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(Color(nsColor: .windowBackgroundColor).opacity(0.92), in: RoundedRectangle(cornerRadius: 12))
                    .background(.thickMaterial, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).stroke(.primary.opacity(0.15), lineWidth: 1))
                } else if session.aiIndexing {
                    let done = session.aiIndexProgressDone
                    let tot = max(1, session.aiIndexProgressTotal)
                    HStack(spacing: 10) {
                        ProgressView(value: Double(done), total: Double(tot))
                            .tint(.accentColor)
                        Text("Indexing AI: \(done) / \(session.aiIndexProgressTotal)")
                            .font(.caption.monospacedDigit().weight(.semibold))
                            .foregroundStyle(.primary)
                        Button("Pause") {
                            session.pauseAiIndex()
                        }
                        .controlSize(.small)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(Color(nsColor: .windowBackgroundColor).opacity(0.92), in: RoundedRectangle(cornerRadius: 12))
                    .background(.thickMaterial, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).stroke(.primary.opacity(0.15), lineWidth: 1))
                } else if store.aiEnabled && (store.aiReady || session.aiReady) && !session.isDriveDisconnected && !session.aiUnindexedDismissed && unindexedAiCount > 0 {
                    HStack(spacing: 10) {
                        Image(systemName: "sparkles")
                            .foregroundStyle(Color.accentColor)
                        Text("\(unindexedAiCount) backed-up item(s) ready for AI indexing")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.primary)
                        Spacer()
                        Button("Dismiss") {
                            session.aiUnindexedDismissed = true
                        }
                        .controlSize(.small)
                        Button("Index Now") {
                            session.startAiIndex(cfg: cfg, indexFaces: store.aiFacesEnabled, indexVideos: store.aiVideosEnabled)
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                    .background(Color(nsColor: .windowBackgroundColor).opacity(0.92), in: RoundedRectangle(cornerRadius: 12))
                    .background(.thickMaterial, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).stroke(.primary.opacity(0.15), lineWidth: 1))
                }

                if !store.aiEnabled && !store.aiPromptDismissed && !store.aiDownloading && (session.aiIndexedCount > 0 || session.aiDbBytes > 0) {
                    HStack(spacing: 10) {
                        Image(systemName: "sparkles")
                            .foregroundStyle(Color.accentColor)
                        Text(store.aiReady
                            ? "This folder has an AI search index (\(session.aiIndexedCount) photos). Enable AI Search here?"
                            : "This folder has an AI search index (\(session.aiIndexedCount) photos). Download ~150 MB models to enable AI Search?"
                        )
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.primary)
                        Spacer()
                        Button("No Thanks") {
                            store.aiPromptDismissed = true
                        }
                        .controlSize(.small)
                        Button(store.aiReady ? "Enable AI Search" : "Enable & Download") {
                            store.setAiEnabled(true, activeUdid: session.device.udid)
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(Color(nsColor: .windowBackgroundColor).opacity(0.92), in: RoundedRectangle(cornerRadius: 12))
                    .background(.thickMaterial, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).stroke(.primary.opacity(0.15), lineWidth: 1))
                    .shadow(color: .black.opacity(0.22), radius: 6, y: 2)
                }

                if session.isRunning {
                    HStack(spacing: 10) {
                        ProgressView()
                            .controlSize(.small)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(session.activityDetail.isEmpty ? session.statusLine : session.activityDetail)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.primary)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            ProgressView(value: session.progressValue)
                                .tint(.accentColor)
                        }
                        Text("\(Int((session.progressValue * 100).rounded()))%")
                            .font(.caption.monospacedDigit().weight(.semibold))
                            .foregroundStyle(.primary)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(Color(nsColor: .windowBackgroundColor).opacity(0.92), in: RoundedRectangle(cornerRadius: 12))
                    .background(.thickMaterial, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).stroke(.primary.opacity(0.15), lineWidth: 1))
                    .shadow(color: .black.opacity(0.28), radius: 8, y: 2)
                }
            }
            .padding(.horizontal, 14)
            .padding(.top, 8)
            .padding(.bottom, 6)
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            HStack(spacing: 10) {
                Text(session.statusLine)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Spacer()
                if session.dedupSavedBytes > 0 {
                    Text("Saved \(ByteCountFormatter.string(fromByteCount: Int64(session.dedupSavedBytes), countStyle: .file)) via BLAKE3")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .background(Color(nsColor: .windowBackgroundColor).opacity(0.90), in: .capsule)
            .background(.thickMaterial, in: .capsule)
            .overlay(Capsule().stroke(.primary.opacity(0.15), lineWidth: 1))
            .shadow(color: .black.opacity(0.28), radius: 8, y: 2)
            .padding(.horizontal, 14)
            .padding(.bottom, 10)
        }
        .navigationTitle(session.device.name)
        .navigationSubtitle(URL(fileURLWithPath: cfg.backupDir).lastPathComponent)
        .searchable(
            text: $session.searchText,
            prompt: store.aiEnabled && (session.aiIndexedCount + session.aiVideoIndexedCount) > 0
                ? "Search photos, videos, or describe scene..."
                : "Search photos & videos"
        )
        .alert("Rename Person", isPresented: Binding(
            get: { session.renamingPerson != nil },
            set: { if !$0 { session.renamingPerson = nil } }
        )) {
            TextField("Name", text: $session.renamePersonDraft)
            Button("Save") {
                if let target = session.renamingPerson {
                    session.renamePerson(clusterId: target.clusterId, name: session.renamePersonDraft, cfg: cfg)
                    session.renamingPerson = nil
                }
            }
            Button("Cancel", role: .cancel) {
                session.renamingPerson = nil
            }
        } message: {
            Text("Enter a name for this person.")
        }
        .onChange(of: session.searchText) { _, newQuery in
            if store.aiEnabled {
                session.scheduleAiSearch(query: newQuery, cfg: cfg)
            } else {
                session.clearAiSearch()
            }
        }
        .alert(session.importAlertTitle ?? "Import Notice", isPresented: Binding(
            get: { session.importAlertMessage != nil },
            set: { if !$0 { session.importAlertMessage = nil; session.importAlertTitle = nil } }
        )) {
            Button("OK", role: .cancel) {
                session.importAlertMessage = nil
                session.importAlertTitle = nil
            }
        } message: {
            Text(session.importAlertMessage ?? "")
        }
        .onKeyPress(.space) {
            if let item = session.selectedItem {
                previewItem(item)
                return .handled
            }
            return .ignored
        }
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button("Import", systemImage: "folder.badge.plus") {
                    let panel = NSOpenPanel()
                    panel.canChooseFiles = true
                    panel.canChooseDirectories = true
                    panel.allowedContentTypes = [.zip, .folder]
                    if panel.runModal() == .OK, let url = panel.url {
                        let alert = NSAlert()
                        alert.messageText = "Keep or delete imported source after verification?"
                        alert.informativeText = "If you choose Delete Verified Originals, loose media files are deleted after BLAKE3 verification, and each .zip archive is deleted only if 100% of its media passes with 0 failures and no non-media files inside."
                        alert.addButton(withTitle: "Keep Source Files")
                        alert.addButton(withTitle: "Delete Verified Originals")
                        alert.addButton(withTitle: "Cancel")
                        let resp = alert.runModal()
                        if resp == .alertFirstButtonReturn {
                            session.importFolder(sourceDir: url.path, cfg: cfg, deleteSource: false)
                        } else if resp == .alertSecondButtonReturn {
                            session.importFolder(sourceDir: url.path, cfg: cfg, deleteSource: true)
                        }
                    }
                }
                .disabled(session.isDriveDisconnected)
                Button("Verify", systemImage: "checkmark.shield") {
                    session.verify(cfg: cfg)
                }
                .disabled(session.isDriveDisconnected)
                Button("Scan", systemImage: "arrow.clockwise") {
                    session.scan(cfg: cfg)
                }
                .keyboardShortcut("r", modifiers: .command)
                if session.isRunning {
                    Button(session.isCancelling ? "Pausing..." : "Pause", systemImage: "pause.fill") {
                        session.cancel()
                    }
                    .labelStyle(.titleAndIcon)
                    .disabled(session.isCancelling)
                } else {
                    if failedCount > 0 {
                        Button("Retry Failed (\(failedCount))", systemImage: "exclamationmark.arrow.circlepath") {
                            session.retryFailed(cfg: cfg)
                        }
                        .disabled(session.device.connection == "offline")
                    }
                    if !backedUpItemsOnDevice.isEmpty && session.device.connection != "offline" {
                        Button("Free Phone Space", systemImage: "iphone.gen3.slash") {
                            session.showFreePhoneConfirm = true
                        }
                        .confirmationDialog(
                            "Free space on \(session.device.name)?",
                            isPresented: $session.showFreePhoneConfirm
                        ) {
                            let bytes = backedUpItemsOnDevice.reduce(UInt64(0)) { $0 + $1.size }
                            let sizeStr = ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
                            Button("Remove \(backedUpItemsOnDevice.count) Verified Originals (\(sizeStr))", role: .destructive) {
                                session.freeUpPhoneSpace(cfg: cfg, remotePaths: backedUpItemsOnDevice.map(\.remotePath))
                            }
                            Button("Cancel", role: .cancel) {}
                        } message: {
                            Text("Verifies local BLAKE3 hashes first, then deletes backed-up copies from your device. Your local backup stays untouched.")
                        }
                    }
                    if !session.selectedIds.isEmpty && session.device.connection != "offline" {
                        Button("Back Up Selected (\(session.selectedIds.count))") {
                            session.startBackup(cfg: cfg, onlyRemotePaths: Array(session.selectedIds))
                        }
                    }
                    Button(session.isPaused ? "Resume" : "Backup", systemImage: "play.fill") {
                        session.startBackup(cfg: cfg)
                    }
                    .labelStyle(.titleAndIcon)
                    .buttonStyle(.borderedProminent)
                    .disabled(session.device.connection == "offline" || session.isDriveDisconnected)
                }
            }
        }
        .inspector(isPresented: Binding(
            get: { session.selectedItem != nil },
            set: {
                if !$0 {
                    session.selectedItem = nil
                    session.selectedIds.removeAll()
                }
            }
        )) {
            if let item = session.selectedItem {
                VStack(alignment: .leading, spacing: 12) {
                    HStack {
                        Text("Details")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button {
                            session.selectedItem = nil
                            session.selectedIds.removeAll()
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .font(.body)
                                .foregroundStyle(.secondary)
                        }
                        .buttonStyle(.plain)
                        .keyboardShortcut(.escape, modifiers: [])
                        .help("Close Details (Esc)")
                    }
                    if let nsImg = session.inspectorImage {
                        Image(nsImage: nsImg)
                            .resizable()
                            .aspectRatio(contentMode: .fit)
                            .frame(maxWidth: .infinity)
                            .clipShape(RoundedRectangle(cornerRadius: 8))
                    } else {
                        RoundedRectangle(cornerRadius: 8)
                            .fill(.quaternary)
                            .aspectRatio(4 / 3, contentMode: .fit)
                            .frame(maxWidth: .infinity)
                            .overlay {
                                Image(systemName: "photo")
                                    .font(.title2)
                                    .foregroundStyle(.secondary)
                            }
                    }
                    Text(item.fileName).font(.headline)
                    Text(ByteCountFormatter.string(fromByteCount: Int64(item.size), countStyle: .file))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Text(item.status.label)
                        .font(.caption.weight(.medium))

                    if let dest = item.destName {
                        let fullURL = URL(fileURLWithPath: cfg.backupDir).appendingPathComponent(dest)
                        Button("Quick Look") {
                            QuickLookCoordinator.shared.preview(url: fullURL)
                        }
                        .frame(maxWidth: .infinity)

                        Button("Reveal in Finder") {
                            NSWorkspace.shared.activateFileViewerSelecting([fullURL])
                        }
                        .frame(maxWidth: .infinity)

                        Button("Delete from Disk", role: .destructive) {
                            session.showDeleteConfirm = true
                        }
                        .frame(maxWidth: .infinity)
                        .confirmationDialog(
                            "Delete \(item.fileName) from backup disk?",
                            isPresented: $session.showDeleteConfirm
                        ) {
                            Button("Delete", role: .destructive) {
                                session.deleteFromDisk(item: item, cfg: cfg)
                            }
                            Button("Cancel", role: .cancel) {}
                        }
                    }
                    Spacer()
                }
                .padding(16)
                .inspectorColumnWidth(min: 240, ideal: 280, max: 520)
                .task(id: "\(item.remotePath)|\(item.destName ?? "")|\(session.thumbnails[item.remotePath]?.path ?? "")") {
                    session.loadInspectorImage(for: item, backupDir: cfg.backupDir)
                }
            }
        }
    }

    private func previewItem(_ item: MediaItemInfo) {
        if let dest = item.destName {
            QuickLookCoordinator.shared.preview(
                url: URL(fileURLWithPath: cfg.backupDir).appendingPathComponent(dest)
            )
        } else if let thumb = session.thumbnails[item.remotePath] {
            QuickLookCoordinator.shared.preview(url: thumb)
        }
    }

    private func statusTextColor(_ status: FileStatus) -> Color {
        switch status {
        case .backedUp: .green
        case .pending: .orange
        case .archived: .secondary
        case .failed: .red
        }
    }
}

struct PhotoTileView: View {
    let item: MediaItemInfo
    let nsImage: NSImage?
    let isSelected: Bool

    private var fileExt: String {
        URL(fileURLWithPath: item.fileName).pathExtension.uppercased()
    }

    private var isVideo: Bool {
        fileExt == "MOV" || fileExt == "MP4"
    }

    var body: some View {
        Color.clear
            .aspectRatio(1, contentMode: .fit)
            .overlay {
                ZStack {
                    Rectangle()
                        .fill(.quaternary)

                    if let nsImg = nsImage {
                        Image(nsImage: nsImg)
                            .resizable()
                            .scaledToFill()
                    } else {
                        VStack(spacing: 4) {
                            Image(systemName: fileExt == "AAE" ? "slider.horizontal.3" : (isVideo ? "video.fill" : "photo"))
                                .font(.title2)
                                .foregroundStyle(.secondary)
                            Text(fileExt)
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(.secondary)
                        }
                    }
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 8))
            .overlay(alignment: .bottom) {
                HStack(spacing: 4) {
                    if isVideo {
                        Image(systemName: "video.fill")
                            .font(.caption2)
                            .foregroundStyle(.white)
                    }
                    Text(item.fileName)
                        .font(.caption2.weight(.medium))
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .foregroundStyle(.white)
                    Spacer(minLength: 2)
                    Image(systemName: statusIcon)
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(.white, statusColor)
                }
                .padding(.horizontal, 7)
                .padding(.vertical, 5)
                .background(
                    LinearGradient(
                        colors: [.clear, .black.opacity(0.68)],
                        startPoint: .top,
                        endPoint: .bottom
                    )
                )
            }
            .clipShape(RoundedRectangle(cornerRadius: 8))
            .contentShape(RoundedRectangle(cornerRadius: 8))
            .overlay(
                RoundedRectangle(cornerRadius: 8)
                    .stroke(isSelected ? Color.accentColor : Color.clear, lineWidth: isSelected ? 3 : 0)
            )
            .help("\(item.fileName) • \(item.status.label)")
    }

    private var statusIcon: String {
        switch item.status {
        case .backedUp: "checkmark.circle.fill"
        case .pending: "arrow.down.circle.fill"
        case .archived: "internaldrive.fill"
        case .failed: "exclamationmark.circle.fill"
        }
    }

    private var statusColor: Color {
        switch item.status {
        case .backedUp: .green
        case .pending: .orange
        case .archived: .gray
        case .failed: .red
        }
    }
}
