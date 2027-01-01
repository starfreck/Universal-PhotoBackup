import SwiftUI
import AppKit
import ImageIO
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
            .safeAreaInset(edge: .bottom, spacing: 0) {
                VStack(spacing: 0) {
                    Divider()
                    VStack(spacing: 4) {
                        Button {
                            store.addExistingBackupFolder()
                        } label: {
                            Label("Add Backup Folder...", systemImage: "folder.badge.plus")
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)

                        SettingsLink {
                            Label("Settings...", systemImage: "gearshape")
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(6)
                }
                .background(.bar)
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
            Button("Copy Error") {
                copyErrorToPasteboard(store.alertMessage ?? "")
            }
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
                ScrollViewReader { scrollProxy in
                    ScrollView {
                        LazyVGrid(columns: columns, spacing: 8) {
                            ForEach(filteredItems) { item in
                                PhotoTileView(
                                    item: item,
                                    thumbStore: session.thumbStore,
                                    isSelected: session.selectedIds.contains(item.id) || session.selectedItem?.id == item.id
                                )
                                .id(item.id)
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
                                if NSEvent.modifierFlags.contains(.shift),
                                   let anchor = session.lastSelectedAnchorId,
                                   let aIdx = filteredItems.firstIndex(where: { $0.id == anchor }),
                                   let bIdx = filteredItems.firstIndex(where: { $0.id == item.id }) {
                                    let lo = min(aIdx, bIdx)
                                    let hi = max(aIdx, bIdx)
                                    session.selectedIds = Set(filteredItems[lo...hi].map(\.id))
                                    session.selectedItem = item
                                } else if NSEvent.modifierFlags.contains(.command) {
                                    if session.selectedIds.contains(item.id) {
                                        session.selectedIds.remove(item.id)
                                    } else {
                                        session.selectedIds.insert(item.id)
                                    }
                                    session.lastSelectedAnchorId = item.id
                                    session.selectedItem = session.selectedIds.first.flatMap { id in
                                        filteredItems.first { $0.id == id }
                                    }
                                } else if session.selectedIds == [item.id] {
                                    session.selectedIds.removeAll()
                                    session.selectedItem = nil
                                    session.lastSelectedAnchorId = nil
                                } else {
                                    session.selectedIds = [item.id]
                                    session.selectedItem = item
                                    session.lastSelectedAnchorId = item.id
                                }
                            }
                        }
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                }
                .onChange(of: session.jumpToItemId) { _, target in
                    if let target {
                        withAnimation(.easeInOut(duration: 0.2)) {
                            scrollProxy.scrollTo(target, anchor: .top)
                        }
                        session.jumpToItemId = nil
                    }
                }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .safeAreaInset(edge: .top, spacing: 0) {
            VStack(spacing: 0) {
                HStack(spacing: 12) {
                    if store.aiEnabled && store.aiFacesEnabled && !session.aiPeople.isEmpty {
                        Picker("", selection: $session.activeSection) {
                            Text("Photos").tag(LibrarySection.photos)
                            Text("People (\(session.aiPeople.count))").tag(LibrarySection.people)
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        .fixedSize()
                    }

                    if session.activeSection == .photos {
                        Picker("", selection: $session.filter) {
                            ForEach(FilterMode.allCases.filter { !session.device.isAndroid || $0 != .aae }) { mode in
                                Text(mode.rawValue).tag(mode)
                            }
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                    }

                    Spacer(minLength: 8)

                    if session.activeSection == .photos || session.selectedPersonClusterId != nil {
                        Picker("", selection: $session.viewMode) {
                            Image(systemName: "square.grid.2x2")
                                .help("Grid View")
                                .tag(ViewMode.grid)
                            Image(systemName: "list.bullet")
                                .help("Table View")
                                .tag(ViewMode.table)
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        .fixedSize()
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)

                if session.activeSection == .people,
                   let selId = session.selectedPersonClusterId,
                   let selPerson = session.aiPeople.first(where: { $0.clusterId == selId }) {
                    Divider()
                    HStack(spacing: 10) {
                        Button {
                            session.selectPerson(nil, cfg: cfg)
                        } label: {
                            Label("All People", systemImage: "chevron.left")
                        }
                        .controlSize(.small)

                        PersonAvatarThumbView(thumbStore: session.thumbStore, clusterId: selId, size: 30)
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
                            Button("Export (\(picked.count))...") {
                                let panel = NSOpenPanel()
                                panel.canChooseFiles = false
                                panel.canChooseDirectories = true
                                panel.canCreateDirectories = true
                                panel.prompt = "Export Here"
                                if panel.runModal() == .OK, let url = panel.url {
                                    session.exportFiles(cfg: cfg, destDir: url.path, remotePaths: picked)
                                }
                            }
                            .controlSize(.small)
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
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                }

                if (!session.places.isEmpty || (store.aiEnabled && (session.aiIndexedCount + session.aiVideoIndexedCount) > 0)) && session.activeSection == .photos {
                    Divider()
                    HStack(spacing: 8) {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 8) {
                                if !session.places.isEmpty {
                                    Menu {
                                        Button("All Places") {
                                            session.selectedPlace = nil
                                        }
                                        Divider()
                                        ForEach(session.places.prefix(40)) { pl in
                                            Button("\(pl.name) (\(pl.count))") {
                                                session.selectedPlace = pl.name
                                            }
                                        }
                                    } label: {
                                        Label(session.selectedPlace ?? "Places", systemImage: "mappin.and.ellipse")
                                    }
                                    .controlSize(.small)
                                }
                                Menu {
                                    ForEach(SortOrder.allCases, id: \.self) { opt in
                                        Button {
                                            session.sortOrder = opt
                                        } label: {
                                            if session.sortOrder == opt {
                                                Label(opt.rawValue, systemImage: "checkmark")
                                            } else {
                                                Text(opt.rawValue)
                                            }
                                        }
                                    }
                                } label: {
                                    Label(session.sortOrder.rawValue, systemImage: "arrow.up.arrow.down")
                                }
                                .controlSize(.small)
                                let years = session.availableYears
                                if !years.isEmpty {
                                    Menu {
                                        ForEach(years, id: \.self) { yr in
                                            Button(String(yr)) {
                                                if let tid = session.firstItemId(forYear: yr) {
                                                    session.jumpToItemId = tid
                                                }
                                            }
                                        }
                                    } label: {
                                        Label("Year", systemImage: "calendar")
                                    }
                                    .controlSize(.small)
                                }
                                if store.aiEnabled && (session.aiIndexedCount + session.aiVideoIndexedCount) > 0 {
                                    ForEach([
                                        ("Screenshots", "iphone", "screenshot phone screen app interface text"),
                                        ("Documents", "doc.text", "document receipt invoice paper text page"),
                                        ("Selfies", "person.crop.square", "selfie close up face portrait smiling"),
                                        ("Night", "moon.stars", "night dark evening city lights sky"),
                                    ], id: \.0) { label, icon, query in
                                        let isActive = session.searchText == query
                                        if isActive {
                                            Button {
                                                session.searchText = ""
                                            } label: {
                                                Label(label, systemImage: icon)
                                            }
                                            .controlSize(.small)
                                            .buttonStyle(.borderedProminent)
                                        } else {
                                            Button {
                                                session.searchText = query
                                            } label: {
                                                Label(label, systemImage: icon)
                                            }
                                            .controlSize(.small)
                                            .buttonStyle(.bordered)
                                        }
                                    }
                                }
                                if !session.searchText.isEmpty || session.selectedPlace != nil {
                                    Button("Clear") {
                                        session.searchText = ""
                                        session.selectedPlace = nil
                                    }
                                    .controlSize(.small)
                                }
                            }
                        }
                        if !session.selectedIds.isEmpty {
                            Button("Export (\(session.selectedIds.count))...") {
                                let panel = NSOpenPanel()
                                panel.canChooseFiles = false
                                panel.canChooseDirectories = true
                                panel.canCreateDirectories = true
                                panel.prompt = "Export Here"
                                if panel.runModal() == .OK, let url = panel.url {
                                    session.exportFiles(cfg: cfg, destDir: url.path, remotePaths: Array(session.selectedIds))
                                }
                            }
                            .controlSize(.small)
                        }
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                }

                if store.aiDownloading || session.aiDownloading {
                    let frac = store.aiDownloading ? store.aiDownloadProgress : session.aiDownloadProgress
                    let msg = !store.aiDownloadDetail.isEmpty ? store.aiDownloadDetail : session.aiDownloadDetail
                    Divider()
                    HStack(spacing: 10) {
                        ProgressView(value: frac)
                            .tint(.accentColor)
                        Text(msg.isEmpty ? "Downloading AI models..." : msg)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                } else if session.aiIndexing {
                    let done = session.aiIndexProgressDone
                    let tot = max(1, session.aiIndexProgressTotal)
                    Divider()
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
                    .padding(.vertical, 7)
                } else if let notice = session.aiNoticeMessage {
                    Divider()
                    HStack(spacing: 10) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                        Text(notice)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(2)
                            .textSelection(.enabled)
                        Spacer()
                        Button("Copy Error") {
                            copyErrorToPasteboard(notice)
                        }
                        .controlSize(.small)
                        Button("Dismiss") {
                            session.aiNoticeMessage = nil
                        }
                        .controlSize(.small)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                } else if store.aiEnabled && (store.aiReady || session.aiReady) && !session.isDriveDisconnected && !session.aiUnindexedDismissed && unindexedAiCount > 0 {
                    Divider()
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
                            session.startAiIndex(cfg: cfg, indexFaces: store.aiFacesEnabled, indexVideos: store.aiVideosEnabled, packId: store.aiPackId)
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                }

                if !store.aiEnabled && !store.aiPromptDismissed && !store.aiDownloading && (session.aiIndexedCount > 0 || session.aiDbBytes > 0) {
                    Divider()
                    HStack(spacing: 10) {
                        Image(systemName: "sparkles")
                            .foregroundStyle(Color.accentColor)
                        Text(store.aiReady
                            ? "This folder has an AI search index (\(session.aiIndexedCount) photos). Enable AI Search here?"
                            : "This folder has an AI search index (\(session.aiIndexedCount) photos). Download ~165 MB models to enable AI Search?"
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
                    .padding(.vertical, 7)
                }

                if session.isRunning {
                    Divider()
                    HStack(spacing: 10) {
                        ProgressView()
                            .controlSize(.small)
                        Text(session.activityDetail.isEmpty ? session.statusLine : session.activityDetail)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        ProgressView(value: session.progressValue)
                            .tint(.accentColor)
                            .frame(maxWidth: 260)
                        Text("\(Int((session.progressValue * 100).rounded()))%")
                            .font(.caption.monospacedDigit().weight(.semibold))
                            .foregroundStyle(.primary)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                }
                Divider()
            }
            .background(.bar)
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: 0) {
                Divider()
                HStack(spacing: 10) {
                    Text(session.statusLine)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .textSelection(.enabled)
                    if isErrorStatusLine(session.statusLine) {
                        Button("Copy Error") {
                            copyErrorToPasteboard(session.statusLine)
                        }
                        .controlSize(.mini)
                    }
                    Spacer()
                    if session.dedupSavedBytes > 0 {
                        Text("Saved \(ByteCountFormatter.string(fromByteCount: Int64(session.dedupSavedBytes), countStyle: .file)) via BLAKE3")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
            }
            .background(.bar)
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
            Button("Copy Error") {
                copyErrorToPasteboard(session.importAlertMessage ?? "")
            }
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
        .onKeyPress(.leftArrow) {
            if let curr = session.selectedItem,
               let idx = filteredItems.firstIndex(where: { $0.id == curr.id }),
               idx > 0 {
                let next = filteredItems[idx - 1]
                session.selectedItem = next
                session.selectedIds = [next.id]
                session.lastSelectedAnchorId = next.id
                return .handled
            }
            return .ignored
        }
        .onKeyPress(.rightArrow) {
            if let curr = session.selectedItem,
               let idx = filteredItems.firstIndex(where: { $0.id == curr.id }),
               idx + 1 < filteredItems.count {
                let next = filteredItems[idx + 1]
                session.selectedItem = next
                session.selectedIds = [next.id]
                session.lastSelectedAnchorId = next.id
                return .handled
            }
            return .ignored
        }
        .onKeyPress(characters: CharacterSet(charactersIn: "a")) { press in
            if press.modifiers.contains(.command) && !filteredItems.isEmpty {
                session.selectedIds = Set(filteredItems.map(\.id))
                session.selectedItem = filteredItems.first
                return .handled
            }
            return .ignored
        }
        .sheet(isPresented: $session.showSkippedSheet) {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text("Unreadable Files (\(session.aiSkippedItems.count))")
                        .font(.headline)
                    Spacer()
                    Button("Done") { session.showSkippedSheet = false }
                }
                if session.aiSkippedItems.isEmpty {
                    Text("No unreadable files recorded.")
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    List(session.aiSkippedItems) { sk in
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(sk.relPath).font(.callout.monospaced())
                                Text(sk.reason).font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button("Reveal") {
                                let url = URL(fileURLWithPath: cfg.backupDir).appendingPathComponent(sk.relPath)
                                NSWorkspace.shared.activateFileViewerSelecting([url])
                            }
                            .controlSize(.small)
                        }
                    }
                }
            }
            .padding(16)
            .frame(width: 560, height: 380)
        }
        .sheet(isPresented: $session.showDuplicatesSheet) {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text("Near-Duplicate & Burst Groups (\(session.aiDuplicateGroups.count))")
                        .font(.headline)
                    Spacer()
                    Button("Done") { session.showDuplicatesSheet = false }
                }
                if session.aiDuplicateGroups.isEmpty {
                    Text("No near-duplicates found (similarity ≥ 0.96 within 24h).")
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    List(session.aiDuplicateGroups) { grp in
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(Array(grp.items.enumerated()), id: \.element.id) { idx, dup in
                                HStack {
                                    Text(idx == 0 ? "KEEP" : String(format: "%.0f%%", dup.similarity * 100))
                                        .font(.caption2.bold())
                                        .foregroundStyle(idx == 0 ? .green : .orange)
                                        .frame(width: 44, alignment: .leading)
                                    Text(dup.destName).font(.caption.monospaced()).lineLimit(1)
                                    Spacer()
                                    Text(ByteCountFormatter.string(fromByteCount: Int64(dup.fileSize), countStyle: .file))
                                        .font(.caption2).foregroundStyle(.secondary)
                                    Button("Reveal") {
                                        let url = URL(fileURLWithPath: cfg.backupDir).appendingPathComponent(dup.destName)
                                        NSWorkspace.shared.activateFileViewerSelecting([url])
                                    }
                                    .controlSize(.mini)
                                }
                            }
                        }
                        .padding(.vertical, 4)
                    }
                }
            }
            .padding(16)
            .frame(width: 620, height: 420)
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
                Menu {
                    Button("Quick Verify (Newest 200)", systemImage: "bolt.shield") {
                        session.verify(cfg: cfg, sampleLimit: 200)
                    }
                    .disabled(session.isDriveDisconnected)
                    Button("Mirror to Second Drive...", systemImage: "externaldrive.badge.plus") {
                        let panel = NSOpenPanel()
                        panel.canChooseFiles = false
                        panel.canChooseDirectories = true
                        panel.canCreateDirectories = true
                        panel.prompt = "Mirror Here"
                        if panel.runModal() == .OK, let url = panel.url {
                            session.mirrorBackup(cfg: cfg, destDir: url.path)
                        }
                    }
                    .disabled(session.isDriveDisconnected)
                    Divider()
                    Button("Find Near-Duplicates...", systemImage: "square.on.square") {
                        session.findNearDuplicates(cfg: cfg)
                    }
                    Button("Unreadable Files...", systemImage: "exclamationmark.triangle") {
                        session.loadSkippedFiles(cfg: cfg)
                    }
                } label: {
                    Label("Tools", systemImage: "ellipsis.circle")
                }
                .help("Library Tools")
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
                    if let loc = item.location, !loc.isEmpty {
                        Label(loc, systemImage: "mappin.and.ellipse")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }

                    if let dest = item.destName {
                        let fullURL = URL(fileURLWithPath: cfg.backupDir).appendingPathComponent(dest)
                        VStack(spacing: 8) {
                            HStack(spacing: 8) {
                                Button {
                                    QuickLookCoordinator.shared.preview(url: fullURL)
                                } label: {
                                    Label("Quick Look", systemImage: "eye")
                                        .frame(maxWidth: .infinity)
                                }
                                .controlSize(.regular)

                                Button {
                                    NSWorkspace.shared.activateFileViewerSelecting([fullURL])
                                } label: {
                                    Label("Reveal", systemImage: "folder")
                                        .frame(maxWidth: .infinity)
                                }
                                .controlSize(.regular)
                                .help("Reveal in Finder")
                            }

                            if session.activeSection == .people, let selCid = session.selectedPersonClusterId {
                                Divider()
                                    .padding(.vertical, 2)
                                if session.aiPeople.count > 1 {
                                    Button {
                                        session.reassignRequest = ReassignPersonRequest(sourceClusterId: selCid, remotePaths: [item.remotePath])
                                    } label: {
                                        Label("Move to Person...", systemImage: "person.2")
                                            .frame(maxWidth: .infinity)
                                    }
                                    .controlSize(.regular)
                                }
                                Button(role: .destructive) {
                                    session.unassignPhotosFromPerson(clusterId: selCid, remotePaths: [item.remotePath], cfg: cfg)
                                } label: {
                                    Label("Not This Person", systemImage: "person.crop.circle.badge.minus")
                                        .frame(maxWidth: .infinity)
                                }
                                .controlSize(.regular)
                            }

                            Divider()
                                .padding(.vertical, 2)

                            Button(role: .destructive) {
                                session.showDeleteConfirm = true
                            } label: {
                                Label("Delete from Disk", systemImage: "trash")
                                    .frame(maxWidth: .infinity)
                            }
                            .controlSize(.regular)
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

                        Divider()
                            .padding(.vertical, 4)

                        InspectorMetadataSection(item: item, fileURL: fullURL)
                    } else {
                        Divider()
                            .padding(.vertical, 4)

                        InspectorMetadataSection(item: item, fileURL: nil)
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
        .clipShape(Circle())
        .overlay(Circle().stroke(Color.primary.opacity(0.12), lineWidth: 0.75))
    }
}

struct PeopleGridView: View {
    @ObservedObject var session: DeviceSession
    let people: [AiPersonInfo]
    let cfg: DeviceConfig

    private let columns = [GridItem(.adaptive(minimum: 132, maximum: 168), spacing: 14)]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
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
                    LazyVGrid(columns: columns, spacing: 16) {
                        ForEach(people) { person in
                            VStack(spacing: 6) {
                                PersonAvatarThumbView(thumbStore: session.thumbStore, clusterId: person.clusterId, size: 112)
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
                                        .padding(4)
                                    }
                                Text(person.displayName)
                                    .font(.callout.weight(person.name.isEmpty ? .regular : .semibold))
                                    .multilineTextAlignment(.center)
                                    .lineLimit(1)
                                    .truncationMode(.tail)
                                Text("\(person.photoCount) photos")
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                            .padding(.vertical, 6)
                            .padding(.horizontal, 4)
                            .contentShape(Rectangle())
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
            .overlay(alignment: .topLeading) {
                if item.isLivePhoto == true {
                    Text("LIVE")
                        .font(.system(size: 9, weight: .bold))
                        .padding(.horizontal, 5)
                        .padding(.vertical, 2)
                        .background(.black.opacity(0.62), in: Capsule())
                        .foregroundStyle(.white)
                        .padding(6)
                }
            }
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

private func copyErrorToPasteboard(_ text: String) {
    guard !text.isEmpty else { return }
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(text, forType: .string)
}

private func isErrorStatusLine(_ line: String) -> Bool {
    line.hasPrefix("Error:")
        || line.hasPrefix("AI error:")
        || line.hasPrefix("AI indexing skipped")
        || line.hasPrefix("Warning:")
        || line.contains("failed")
}

private struct InspectorMetadataSection: View {
    let item: MediaItemInfo
    let fileURL: URL?

    private static let dateFormatter: DateFormatter = {
        let df = DateFormatter()
        df.dateStyle = .medium
        df.timeStyle = .short
        return df
    }()

    private var rows: [(String, String)] {
        var list: [(String, String)] = []
        if item.mtimeSecs > 0 {
            let d = Date(timeIntervalSince1970: TimeInterval(item.mtimeSecs))
            list.append(("Date", Self.dateFormatter.string(from: d)))
        }
        let ext = URL(fileURLWithPath: item.fileName).pathExtension.uppercased()
        if !ext.isEmpty {
            list.append(("Type", ext))
        }
        list.append(("Size", ByteCountFormatter.string(fromByteCount: Int64(item.size), countStyle: .file)))
        if let loc = item.location, !loc.isEmpty {
            list.append(("Location", loc))
        }
        if let url = fileURL,
           let src = CGImageSourceCreateWithURL(url as CFURL, nil),
           let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any] {
            if let exif = props[kCGImagePropertyExifDictionary] as? [CFString: Any],
               let orig = (exif[kCGImagePropertyExifDateTimeOriginal] as? String)
                   ?? (exif[kCGImagePropertyExifDateTimeDigitized] as? String) {
                list.append(("EXIF Date", orig))
            } else {
                list.append(("EXIF Date", "None"))
            }
            if let w = props[kCGImagePropertyPixelWidth] as? Int,
               let h = props[kCGImagePropertyPixelHeight] as? Int {
                list.append(("Dimensions", "\(w) × \(h)"))
            }
            if let tiff = props[kCGImagePropertyTIFFDictionary] as? [CFString: Any] {
                let make = (tiff[kCGImagePropertyTIFFMake] as? String)?.trimmingCharacters(in: .whitespaces) ?? ""
                let model = (tiff[kCGImagePropertyTIFFModel] as? String)?.trimmingCharacters(in: .whitespaces) ?? ""
                let cam = [make, model].filter { !$0.isEmpty }.joined(separator: " ")
                if !cam.isEmpty {
                    list.append(("Camera", cam))
                }
            }
            if let gps = props[kCGImagePropertyGPSDictionary] as? [CFString: Any],
               let lat = gps[kCGImagePropertyGPSLatitude] as? Double,
               let lon = gps[kCGImagePropertyGPSLongitude] as? Double {
                let latRef = (gps[kCGImagePropertyGPSLatitudeRef] as? String) == "S" ? -lat : lat
                let lonRef = (gps[kCGImagePropertyGPSLongitudeRef] as? String) == "W" ? -lon : lon
                list.append(("GPS", String(format: "%.4f, %.4f", latRef, lonRef)))
            }
        }
        if let dest = item.destName, !dest.isEmpty {
            list.append(("Path", dest))
        }
        return list
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Metadata")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
            ForEach(rows, id: \.0) { label, value in
                HStack(alignment: .top, spacing: 8) {
                    Text(label)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .frame(width: 68, alignment: .leading)
                    Text(value)
                        .font(.caption)
                        .foregroundStyle(.primary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
