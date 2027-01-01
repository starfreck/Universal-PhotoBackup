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

    private var failedCount: Int { session.failedCount }
    private var backedUpItemsOnDevice: [MediaItemInfo] { session.backedUpOnDeviceItems }
    private var filteredItems: [MediaItemInfo] { session.filteredItems }

    private var unindexedAiCount: Int {
        let p = max(0, session.aiTotalCount - session.aiIndexedCount)
        let v = store.aiVideosEnabled ? max(0, session.aiVideoTotalCount - session.aiVideoIndexedCount) : 0
        return p + v
    }

    private func formatTimestampMs(_ ms: UInt64) -> String {
        let secs = Int(ms / 1000)
        return String(format: "%d:%02d", secs / 60, secs % 60)
    }

    private var filteredPeople: [AiPersonInfo] {
        let q = session.peopleSearchText.trimmingCharacters(in: .whitespacesAndNewlines)
        return session.aiPeople.filter { p in
            if !session.peopleShowSinglePhoto && p.photoCount < 2 && p.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                return false
            }
            if q.isEmpty { return true }
            return p.displayName.localizedCaseInsensitiveContains(q)
        }
    }

    var body: some View {
        Group {
            if session.activeSection == .people && session.selectedPersonClusterId == nil {
                PeopleGridView(
                    session: session,
                    people: filteredPeople,
                    cfg: cfg
                )
            } else if filteredItems.isEmpty {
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
                            ThumbRowImage(thumbStore: session.thumbStore, remotePath: item.remotePath)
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
                                thumbStore: session.thumbStore,
                                isSelected: session.selectedIds.contains(item.id) || session.selectedItem?.id == item.id
                            )
                            .contextMenu {
                                if let selCid = session.selectedPersonClusterId {
                                    let targetPaths = session.selectedIds.contains(item.id) ? Array(session.selectedIds) : [item.remotePath]
                                    if session.aiPeople.count > 1 {
                                        Button("Move to Another Person...") {
                                            session.reassignRequest = ReassignPersonRequest(sourceClusterId: selCid, remotePaths: targetPaths)
                                        }
                                    }
                                    Button("Not This Person", role: .destructive) {
                                        session.unassignPhotosFromPerson(clusterId: selCid, remotePaths: targetPaths, cfg: cfg)
                                    }
                                    Divider()
                                }
                                if let dest = item.destName {
                                    let url = URL(fileURLWithPath: cfg.backupDir).appendingPathComponent(dest)
                                    Button("Quick Look") { QuickLookCoordinator.shared.preview(url: url) }
                                    Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
                                }
                            }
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
                        if store.aiEnabled && store.aiFacesEnabled && !session.aiPeople.isEmpty {
                            HStack(spacing: 2) {
                                ForEach(LibrarySection.allCases) { sec in
                                    let isActive = session.activeSection == sec
                                    Button {
                                        withAnimation(.easeInOut(duration: 0.16)) {
                                            session.activeSection = sec
                                        }
                                    } label: {
                                        Text(sec == .people ? "People (\(session.aiPeople.count))" : sec.rawValue)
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
                        }

                        if session.activeSection == .photos {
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
                        }

                        Spacer()

                        if session.activeSection == .photos || session.selectedPersonClusterId != nil {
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
                }

                if session.activeSection == .people,
                   let selId = session.selectedPersonClusterId,
                   let selPerson = session.aiPeople.first(where: { $0.clusterId == selId }) {
                    HStack(spacing: 10) {
                        Button {
                            session.selectPerson(nil, cfg: cfg)
                        } label: {
                            Label("All People", systemImage: "chevron.left")
                        }
                        .controlSize(.small)

                        PersonAvatarThumbView(thumbStore: session.thumbStore, clusterId: selId, size: 34)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(selPerson.displayName)
                                .font(.subheadline.weight(.semibold))
                            Text("\(filteredItems.count) photos")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }

                        Button {
                            session.renamePersonDraft = selPerson.name
                            session.renamingPerson = selPerson
                        } label: {
                            Label("Rename", systemImage: "pencil")
                        }
                        .controlSize(.small)

                        if session.aiPeople.count > 1 {
                            Button("Merge Into...") {
                                session.mergingPerson = selPerson
                            }
                            .controlSize(.small)
                        }

                        Button("Hide", role: .destructive) {
                            session.hidePerson(clusterId: selId, cfg: cfg)
                        }
                        .controlSize(.small)

                        Spacer()

                        if !session.selectedIds.isEmpty {
                            let picked = Array(session.selectedIds)
                            if session.aiPeople.count > 1 {
                                Button("Move Selected (\(picked.count))...") {
                                    session.reassignRequest = ReassignPersonRequest(sourceClusterId: selId, remotePaths: picked)
                                }
                                .controlSize(.small)
                            }
                            Button("Not This Person (\(picked.count))", role: .destructive) {
                                session.unassignPhotosFromPerson(clusterId: selId, remotePaths: picked, cfg: cfg)
                            }
                            .controlSize(.small)
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(Color(nsColor: .windowBackgroundColor).opacity(0.92), in: RoundedRectangle(cornerRadius: 12))
                    .background(.thickMaterial, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).stroke(.primary.opacity(0.15), lineWidth: 1))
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
        .sheet(isPresented: $session.showPeopleSheet) {
            PeopleManagerSheet(session: session, cfg: cfg)
        }
        .sheet(item: $session.mergingPerson) { source in
            MergePersonSheet(session: session, source: source, cfg: cfg)
        }
        .sheet(item: $session.reassignRequest) { req in
            ReassignPersonSheet(session: session, request: req, cfg: cfg)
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

                        if session.activeSection == .people, let selCid = session.selectedPersonClusterId {
                            if session.aiPeople.count > 1 {
                                Button("Move to Another Person...") {
                                    session.reassignRequest = ReassignPersonRequest(sourceClusterId: selCid, remotePaths: [item.remotePath])
                                }
                                .frame(maxWidth: .infinity)
                            }
                            Button("Not This Person", role: .destructive) {
                                session.unassignPhotosFromPerson(clusterId: selCid, remotePaths: [item.remotePath], cfg: cfg)
                            }
                            .frame(maxWidth: .infinity)
                        }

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
                .task(id: "\(item.remotePath)|\(item.destName ?? "")|\(session.thumbStore.urls[item.remotePath]?.path ?? "")") {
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
        } else if let thumb = session.thumbStore.urls[item.remotePath] {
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

struct ThumbRowImage: View {
    @ObservedObject var thumbStore: ThumbnailStore
    let remotePath: String

    var body: some View {
        if let nsImg = thumbStore.cachedImage(for: remotePath) {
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
    }
}

struct PersonAvatarThumbView: View {
    @ObservedObject var thumbStore: ThumbnailStore
    let clusterId: Int64
    let size: CGFloat

    var body: some View {
        Group {
            if let img = thumbStore.avatarImage(for: clusterId) {
                Image(nsImage: img)
                    .resizable()
                    .scaledToFill()
            } else {
                ZStack {
                    Color.secondary.opacity(0.18)
                    Image(systemName: "person.fill")
                        .font(.system(size: size * 0.42))
                        .foregroundStyle(.secondary)
                }
            }
        }
        .frame(width: size, height: size)
        .clipShape(RoundedRectangle(cornerRadius: size * 0.24))
    }
}

struct PeopleGridView: View {
    @ObservedObject var session: DeviceSession
    let people: [AiPersonInfo]
    let cfg: DeviceConfig

    private let columns = [GridItem(.adaptive(minimum: 136, maximum: 176), spacing: 12)]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 10) {
                    TextField("Search people by name or #...", text: $session.peopleSearchText)
                        .textFieldStyle(.roundedBorder)
                        .frame(maxWidth: 260)
                    Toggle("Show 1-Photo Faces", isOn: $session.peopleShowSinglePhoto)
                        .toggleStyle(.checkbox)
                    Spacer()
                    Text("\(people.count) of \(session.aiPeople.count) shown")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .padding(.horizontal, 14)

                if people.isEmpty {
                    ContentUnavailableView(
                        "No People Match",
                        systemImage: "person.slash",
                        description: Text("Try clearing search or turn on Show 1-Photo Faces.")
                    )
                    .padding(.top, 40)
                } else {
                    LazyVGrid(columns: columns, spacing: 12) {
                        ForEach(people) { person in
                            VStack(spacing: 6) {
                                PersonAvatarThumbView(thumbStore: session.thumbStore, clusterId: person.clusterId, size: 124)
                                    .overlay(alignment: .topTrailing) {
                                        Menu {
                                            Button("Rename...") {
                                                session.renamePersonDraft = person.name
                                                session.renamingPerson = person
                                            }
                                            if session.aiPeople.count > 1 {
                                                Button("Merge Into...") {
                                                    session.mergingPerson = person
                                                }
                                            }
                                            Button("Hide Person", role: .destructive) {
                                                session.hidePerson(clusterId: person.clusterId, cfg: cfg)
                                            }
                                        } label: {
                                            Image(systemName: "ellipsis.circle.fill")
                                                .font(.body)
                                                .symbolRenderingMode(.palette)
                                                .foregroundStyle(.white, .black.opacity(0.55))
                                        }
                                        .menuStyle(.borderlessButton)
                                        .fixedSize()
                                        .padding(6)
                                    }
                                Text(person.displayName)
                                    .font(.caption.weight(person.name.isEmpty ? .regular : .semibold))
                                    .lineLimit(1)
                                    .truncationMode(.tail)
                                Text("\(person.photoCount) photos")
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                            .padding(8)
                            .background(Color.secondary.opacity(0.08), in: RoundedRectangle(cornerRadius: 12))
                            .contentShape(RoundedRectangle(cornerRadius: 12))
                            .onAppear {
                                session.requestFaceAvatars(for: [person], cfg: cfg)
                            }
                            .onTapGesture {
                                session.selectPerson(person.clusterId, cfg: cfg)
                            }
                            .contextMenu {
                                Button("Rename...") {
                                    session.renamePersonDraft = person.name
                                    session.renamingPerson = person
                                }
                                if session.aiPeople.count > 1 {
                                    Button("Merge Into...") {
                                        session.mergingPerson = person
                                    }
                                }
                                Button("Hide Person", role: .destructive) {
                                    session.hidePerson(clusterId: person.clusterId, cfg: cfg)
                                }
                            }
                        }
                    }
                    .padding(.horizontal, 14)
                    .padding(.bottom, 16)
                }
            }
            .padding(.top, 8)
        }
    }
}

struct ReassignPersonSheet: View {
    @ObservedObject var session: DeviceSession
    let request: ReassignPersonRequest
    let cfg: DeviceConfig
    @Environment(\.dismiss) private var dismiss
    @StateObject private var search = PeopleSearchBox()

    private var targets: [AiPersonInfo] {
        let q = search.query.trimmingCharacters(in: .whitespacesAndNewlines)
        let pool = session.aiPeople.filter { $0.clusterId != request.sourceClusterId }
        if q.isEmpty { return Array(pool.prefix(200)) }
        return pool.filter { $0.displayName.localizedCaseInsensitiveContains(q) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Move \(request.remotePaths.count) Photo(s) To").font(.headline)
                Spacer()
                Button("Cancel") { dismiss() }
            }
            TextField("Search target person...", text: $search.query)
                .textFieldStyle(.roundedBorder)
            List(targets) { target in
                Button {
                    session.reassignPhotosPerson(
                        sourceClusterId: request.sourceClusterId,
                        targetClusterId: target.clusterId,
                        remotePaths: request.remotePaths,
                        cfg: cfg
                    )
                    dismiss()
                } label: {
                    HStack(spacing: 10) {
                        PersonAvatarThumbView(thumbStore: session.thumbStore, clusterId: target.clusterId, size: 32)
                        Text(target.displayName)
                        Spacer()
                        Text("\(target.photoCount) photos").font(.caption).foregroundStyle(.secondary)
                    }
                }
                .buttonStyle(.plain)
            }
        }
        .padding(16)
        .frame(minWidth: 420, minHeight: 400)
    }
}

struct PeopleManagerSheet: View {
    @ObservedObject var session: DeviceSession
    let cfg: DeviceConfig
    @Environment(\.dismiss) private var dismiss
    @StateObject private var search = PeopleSearchBox()

    private var visiblePeople: [AiPersonInfo] {
        let q = search.query.trimmingCharacters(in: .whitespacesAndNewlines)
        if q.isEmpty { return Array(session.aiPeople.prefix(200)) }
        return session.aiPeople.filter {
            $0.displayName.localizedCaseInsensitiveContains(q)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("People (\(session.aiPeople.count))").font(.headline)
                Spacer()
                Button("Done") { dismiss() }
            }
            TextField("Search people by name or #...", text: $search.query)
                .textFieldStyle(.roundedBorder)
            List(visiblePeople) { person in
                HStack(spacing: 10) {
                    Button {
                        session.selectPerson(person.clusterId, cfg: cfg)
                        dismiss()
                    } label: {
                        HStack {
                            Text(person.displayName)
                                .font(.body.weight(person.name.isEmpty ? .regular : .semibold))
                            Spacer()
                            Text("\(person.photoCount) photos")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    Button("Rename") {
                        search.renaming = person
                        search.draft = person.name
                    }
                    .controlSize(.small)
                    if session.aiPeople.count > 1 {
                        Button("Merge...") {
                            dismiss()
                            session.mergingPerson = person
                        }
                        .controlSize(.small)
                    }
                    Button("Hide", role: .destructive) {
                        session.hidePerson(clusterId: person.clusterId, cfg: cfg)
                    }
                    .controlSize(.small)
                }
            }
        }
        .padding(16)
        .frame(minWidth: 480, minHeight: 420)
        .alert("Rename Person", isPresented: Binding(
            get: { search.renaming != nil },
            set: { if !$0 { search.renaming = nil } }
        )) {
            TextField("Name", text: $search.draft)
            Button("Save") {
                if let target = search.renaming {
                    session.renamePerson(clusterId: target.clusterId, name: search.draft, cfg: cfg)
                    search.renaming = nil
                }
            }
            Button("Cancel", role: .cancel) {
                search.renaming = nil
            }
        } message: {
            Text("Enter a name for this person.")
        }
    }
}

struct MergePersonSheet: View {
    @ObservedObject var session: DeviceSession
    let source: AiPersonInfo
    let cfg: DeviceConfig
    @Environment(\.dismiss) private var dismiss
    @StateObject private var search = PeopleSearchBox()

    private var targets: [AiPersonInfo] {
        let q = search.query.trimmingCharacters(in: .whitespacesAndNewlines)
        let pool = session.aiPeople.filter { $0.clusterId != source.clusterId }
        if q.isEmpty { return Array(pool.prefix(200)) }
        return pool.filter { $0.displayName.localizedCaseInsensitiveContains(q) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Merge \(source.displayName) Into").font(.headline)
                Spacer()
                Button("Cancel") { dismiss() }
            }
            TextField("Search target person...", text: $search.query)
                .textFieldStyle(.roundedBorder)
            List(targets) { target in
                Button {
                    session.mergePeople(sourceClusterId: source.clusterId, targetClusterId: target.clusterId, cfg: cfg)
                    dismiss()
                } label: {
                    HStack {
                        Text(target.displayName)
                        Spacer()
                        Text("\(target.photoCount) photos").font(.caption).foregroundStyle(.secondary)
                    }
                }
                .buttonStyle(.plain)
            }
        }
        .padding(16)
        .frame(minWidth: 400, minHeight: 380)
    }
}

@MainActor
final class PeopleSearchBox: ObservableObject {
    @Published var query: String = ""
    @Published var renaming: AiPersonInfo?
    @Published var draft: String = ""
}

struct PhotoTileView: View {
    let item: MediaItemInfo
    @ObservedObject var thumbStore: ThumbnailStore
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

                    if let nsImg = thumbStore.cachedImage(for: item.remotePath) {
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
