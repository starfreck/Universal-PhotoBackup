import SwiftUI
import AppKit

struct SettingsView: View {
    @ObservedObject var store: AppStore

    private var activeSettingsUdid: String? {
        store.selectedDeviceId ?? store.settingsDeviceId ?? store.devices.first?.udid
    }

    var body: some View {
        TabView {
            devicesTab
                .tabItem { Label("Devices", systemImage: "iphone") }

            generalTab
                .tabItem { Label("General", systemImage: "gearshape") }

            aiTab
                .tabItem { Label("AI", systemImage: "sparkles") }

            aboutTab
                .tabItem { Label("About", systemImage: "info.circle") }
        }
        .frame(minWidth: 680, idealWidth: 715, maxWidth: .infinity, minHeight: 520, idealHeight: 680, maxHeight: .infinity)
        .background(ResizableSettingsWindowAccessor())
        .toolbarBackground(Color(nsColor: .windowBackgroundColor), for: .windowToolbar)
        .toolbarBackgroundVisibility(.visible, for: .windowToolbar)
        .alert("Remove Backup Folder from List?", isPresented: Binding(
            get: { store.pendingSettingsRemoveUdid != nil },
            set: { if !$0 { store.pendingSettingsRemoveUdid = nil } }
        )) {
            Button("Remove from List", role: .destructive) {
                if let target = store.pendingSettingsRemoveUdid {
                    store.removeBackupFolder(for: target)
                    store.pendingSettingsRemoveUdid = nil
                }
            }
            Button("Cancel", role: .cancel) {
                store.pendingSettingsRemoveUdid = nil
            }
        } message: {
            Text("Removes this folder from the list only. Your files stay on disk and you can add it back anytime.")
        }
    }

    @ViewBuilder
    private var devicesTab: some View {
        Form {
            if store.devices.isEmpty {
                Section {
                    ContentUnavailableView {
                        Label("No Devices Connected", systemImage: "iphone.slash")
                    } description: {
                        Text("Plug in an iPhone, iPad, or Android phone over USB to configure its backup folder, or add an existing backup folder.")
                    } actions: {
                        Button("Add Backup Folder...") {
                            store.addExistingBackupFolder()
                        }
                        .buttonStyle(.borderedProminent)
                    }
                }
            } else {
                Section {
                    Picker("Device", selection: Binding(
                        get: { activeSettingsUdid ?? "" },
                        set: { newId in
                            store.settingsDeviceId = newId
                            store.selectedDeviceId = newId
                        }
                    )) {
                        ForEach(store.devices) { dev in
                            Label(dev.name, systemImage: dev.symbolName).tag(dev.udid)
                        }
                    }
                    .pickerStyle(.menu)
                }

                if let udid = activeSettingsUdid,
                   let dev = store.devices.first(where: { $0.udid == udid }) {
                    let cfg = store.configs[udid] ?? DeviceConfig(backupDir: "")

                    Section("Backup Destination") {
                        LabeledContent {
                            HStack(spacing: 8) {
                                if !cfg.backupDir.isEmpty {
                                    Button("Reveal") {
                                        NSWorkspace.shared.selectFile(nil, inFileViewerRootedAtPath: cfg.backupDir)
                                    }
                                    .controlSize(.small)
                                    Button("Remove...", role: .destructive) {
                                        store.pendingSettingsRemoveUdid = dev.udid
                                    }
                                    .controlSize(.small)
                                }
                                Button("Choose...") {
                                    if store.pickFolder(for: dev.udid) != nil,
                                       let updated = store.configs[dev.udid] {
                                        store.sessions[dev.udid]?.scan(cfg: updated)
                                    }
                                }
                                .buttonStyle(.borderedProminent)
                                .controlSize(.small)
                            }
                        } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Locked Folder")
                                Text(cfg.backupDir.isEmpty ? "Not selected" : cfg.backupDir)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                        }
                    }

                    Section("Sync & Media Rules") {
                        Toggle("Auto-Backup on USB Connect", isOn: binding(for: udid, keyPath: \.autoBackup))
                        Toggle("Include Videos (.MOV / .MP4)", isOn: binding(for: udid, keyPath: \.includeVideos, rescan: true))
                        if !dev.isAndroid {
                            Toggle("Include .AAE Edit Sidecars", isOn: binding(for: udid, keyPath: \.includeAae, rescan: true))
                            Toggle("Auto-Prune Orphan .AAE Files", isOn: binding(for: udid, keyPath: \.pruneOrphanAae))
                        }
                        Toggle("Prefix Filenames with Date (YYYY-MM-DD_)", isOn: binding(for: udid, keyPath: \.datePrefix))
                        Toggle("Organize New Backups by Month (YYYY/MM/)", isOn: binding(for: udid, keyPath: \.organizeByMonth))
                        if !cfg.backupDir.isEmpty {
                            Button("Reorganize Existing Files to Match Layout") {
                                store.sessions[udid]?.migrateLayout(cfg: cfg)
                            }
                        }
                    }

                    if let sess = store.sessions[udid] {
                        Section("Backup Summary") {
                            let photos = sess.items.filter { !$0.isAae && $0.fileName.lowercased().hasSuffix(".mov") == false && $0.fileName.lowercased().hasSuffix(".mp4") == false }.count
                            let videos = sess.items.filter { $0.fileName.lowercased().hasSuffix(".mov") || $0.fileName.lowercased().hasSuffix(".mp4") }.count
                            LabeledContent("Photos", value: "\(photos)")
                            LabeledContent("Videos", value: "\(videos)")
                            LabeledContent("Dedup Saved", value: "\(ByteCountFormatter.string(fromByteCount: Int64(sess.dedupSavedBytes), countStyle: .file)) (\(sess.dedupSavedCount) skipped)")
                            if let last = sess.lastBackupAt {
                                LabeledContent("Last Backup", value: last.formatted(date: .abbreviated, time: .shortened))
                            }
                        }
                    }
                }
            }
        }
        .formStyle(.grouped)
        .scrollEdgeEffectStyle(.hard, for: .top)
    }

    private var generalTab: some View {
        Form {
            Section("iPhone & iPad Transfer Setting (Recommended)") {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Settings → Apps → Photos → Transfer to Mac or PC → Keep Originals")
                        .font(.callout.weight(.medium))
                    Text("Disables on-the-fly HEIC/MOV conversion on your device so raw originals and BLAKE3 hashes stay intact.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            Section("Android USB Transfer Mode") {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Plug in via USB and choose File Transfer / MTP")
                        .font(.callout.weight(.medium))
                    Text("Scans DCIM, Pictures, Movies, and Download across internal storage and microSD without Developer Mode or USB Debugging. Close Android File Transfer before scanning on macOS.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            Section("Connectivity") {
                Toggle("Allow Wi-Fi Sync (Experimental)", isOn: $store.allowWifi)
                Text("Discovers previously paired iOS devices on your local Wi-Fi network. USB cable is still preferred when plugged in.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Section("Safety & Deduplication") {
                LabeledContent("Folder Lock", value: "1 Device = 1 Folder")
                LabeledContent("Duplicate Handling", value: "Automatic (BLAKE3)")
                LabeledContent("Database", value: "Portable per-folder SQLite")
            }
            Section("Thumbnail Cache") {
                LabeledContent("Cache Limit", value: "512 MB (LRU)")
                Button("Clear Thumbnail Cache") {
                    if let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first {
                        let thumbDir = caches.appendingPathComponent("iphone-backup/thumbs")
                        try? FileManager.default.removeItem(at: thumbDir)
                    }
                }
            }
        }
        .formStyle(.grouped)
        .scrollEdgeEffectStyle(.hard, for: .top)
    }

    private var aiTab: some View {
        Form {
            Section("On-Device AI Search & People (Opt-In)") {
                Toggle("Enable On-Device AI Search", isOn: Binding(
                    get: { store.aiEnabled },
                    set: { store.setAiEnabled($0, activeUdid: activeSettingsUdid) }
                ))
                Picker("Model Pack", selection: Binding(
                    get: { store.aiPackId },
                    set: { store.requestPackSwitch(to: $0, activeUdid: activeSettingsUdid) }
                )) {
                    Text("Light (~128 MB)").tag("light")
                    Text("Accurate (~432 MB)").tag("accurate")
                    Text("Ultra (~823 MB)").tag("ultra")
                }
                .pickerStyle(.segmented)
                if store.aiEnabled {
                    Toggle("Detect Faces & People", isOn: $store.aiFacesEnabled)
                    Toggle("Index Video Keyframes", isOn: $store.aiVideosEnabled)
                }
                Text("100% offline semantic search, face clustering, and video keyframes. Switching packs clears existing vectors in the active folder so models never mix.")
                    .font(.caption)
                    .foregroundStyle(.secondary)

                if store.aiDownloading {
                    VStack(alignment: .leading, spacing: 4) {
                        ProgressView(value: store.aiDownloadProgress)
                        Text(store.aiDownloadDetail)
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                } else if store.aiReady {
                    let modelSize = ByteCountFormatter.string(fromByteCount: Int64(store.aiModelsBytes), countStyle: .file)
                    let activeLabel = store.aiPackId == "ultra" ? "Ultra" : (store.aiPackId == "accurate" ? "Accurate" : "Light / Fast")
                    LabeledContent("Downloaded Models & Runtime", value: "\(activeLabel) • \(modelSize)")
                } else {
                    LabeledContent("Models & Runtime", value: "Not downloaded")
                }

                let unusedPack = store.aiPackId == "accurate" ? "light" : "accurate"
                let unusedBytes = unusedPack == "accurate" ? store.aiAccurateBytes : store.aiLightBytes
                if unusedBytes > 0 {
                    let unusedStr = ByteCountFormatter.string(fromByteCount: Int64(unusedBytes), countStyle: .file)
                    let unusedName = unusedPack == "accurate" ? "Accurate" : "Light / Fast"
                    Button("Remove Unused \(unusedName) Pack (\(unusedStr))") {
                        store.deleteUnusedPack(unusedPack, activeUdid: activeSettingsUdid)
                    }
                }

                if let udid = activeSettingsUdid,
                   let sess = store.sessions[udid],
                   let cfg = store.configs[udid],
                   !cfg.backupDir.isEmpty {
                    let dbStr = sess.aiDbBytes > 0
                        ? " (\(ByteCountFormatter.string(fromByteCount: Int64(sess.aiDbBytes), countStyle: .file)))"
                        : ""
                    let vidStr = sess.aiVideoTotalCount > 0 ? " • \(sess.aiVideoIndexedCount)/\(sess.aiVideoTotalCount) videos" : ""
                    let pplStr = sess.aiPeopleCount > 0 ? " • \(sess.aiPeopleCount) people" : ""
                    LabeledContent("Folder AI Index", value: "\(sess.aiIndexedCount)/\(sess.aiTotalCount) photos\(vidStr)\(pplStr)\(dbStr)")

                    HStack(spacing: 8) {
                        if store.aiEnabled && (store.aiReady || sess.aiReady) {
                            if sess.aiIndexing {
                                Button("Pause Indexing") {
                                    sess.pauseAiIndex()
                                }
                            } else {
                                Button("Index Photos & Videos Now") {
                                    sess.startAiIndex(cfg: cfg, indexFaces: store.aiFacesEnabled, indexVideos: store.aiVideosEnabled, packId: store.aiPackId)
                                }
                                .buttonStyle(.borderedProminent)
                            }
                        }
                        if sess.aiDbBytes > 0 || sess.aiIndexedCount > 0 {
                            Button("Remove Folder AI Index", role: .destructive) {
                                sess.clearAiIndex(cfg: cfg)
                            }
                        }
                    }
                }

                if store.aiReady || store.aiModelsBytes > 0 {
                    Button("Delete AI Models & Runtime", role: .destructive) {
                        store.deleteAiModels(activeUdid: activeSettingsUdid)
                    }
                }
            }
            .onAppear {
                store.refreshAiStatus(udid: activeSettingsUdid)
            }
            .alert("Switch AI Model Pack?", isPresented: Binding(
                get: { store.pendingPackSwitch != nil },
                set: { if !$0 { store.pendingPackSwitch = nil } }
            )) {
                Button("Clear & Switch", role: .destructive) {
                    store.confirmPackSwitch(activeUdid: activeSettingsUdid)
                }
                Button("Cancel", role: .cancel) {
                    store.pendingPackSwitch = nil
                }
            } message: {
                let targetName = store.pendingPackSwitch == "ultra" ? "Ultra (~823 MB)" : (store.pendingPackSwitch == "accurate" ? "Accurate (~432 MB)" : "Light / Fast (~128 MB)")
                Text("Switching to \(targetName) will clear this folder's existing AI index and face clusters so vectors from different models never mix. You can re-index right after.")
            }
        }
        .formStyle(.grouped)
        .scrollEdgeEffectStyle(.hard, for: .top)
    }

    private var aboutTab: some View {
        VStack(spacing: 12) {
            Spacer()
            Image(nsImage: NSApp.applicationIconImage)
                .resizable()
                .interpolation(.high)
                .frame(width: 84, height: 84)
            Text("Universal PhotoBackup")
                .font(.title2.weight(.semibold))
            Text("Version \(Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.5.2")")
                .font(.caption)
                .foregroundStyle(.secondary)
            Text("Fast, memory-safe incremental raw photo & video backup powered by Rust, idevice AFC, and BLAKE3.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 360)

            Divider().frame(maxWidth: 360).padding(.vertical, 4)

            VStack(spacing: 8) {
                HStack(spacing: 10) {
                    Button(store.updateChecking ? "Checking..." : "Check for Updates") {
                        store.checkForUpdates()
                    }
                    .disabled(store.updateChecking || store.updateDownloading)

                    if store.updateAvailable && !store.updateAssetUrl.isEmpty && !store.updateDownloading {
                        Button("Update to v\(store.updateLatestVersion) & Relaunch") {
                            store.installUpdate()
                        }
                        .buttonStyle(.borderedProminent)
                    }
                }
                if store.updateDownloading {
                    ProgressView(value: store.updateProgress)
                        .frame(maxWidth: 300)
                }
                if !store.updateStatusText.isEmpty {
                    Text(store.updateStatusText)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if store.updateAvailable && !store.updateReleaseNotes.isEmpty {
                    ScrollView {
                        Text(store.updateReleaseNotes)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxWidth: 380, maxHeight: 110)
                    .padding(8)
                    .background(.quaternary.opacity(0.4), in: RoundedRectangle(cornerRadius: 8))
                }
            }
            Spacer()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(24)
    }

    private func binding(
        for udid: String,
        keyPath: WritableKeyPath<DeviceConfig, Bool>,
        rescan: Bool = false
    ) -> Binding<Bool> {
        Binding(
            get: { store.configs[udid]?[keyPath: keyPath] ?? false },
            set: { newVal in
                guard var cfg = store.configs[udid] else { return }
                cfg[keyPath: keyPath] = newVal
                store.configs[udid] = cfg
                store.saveConfigs()
                if rescan {
                    store.sessions[udid]?.scan(cfg: cfg)
                }
            }
        )
    }
}

private struct ResizableSettingsWindowAccessor: NSViewRepresentable {
    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        DispatchQueue.main.async {
            guard let win = view.window else { return }
            win.styleMask.insert(.resizable)
            win.minSize = NSSize(width: 680, height: 520)
            win.setContentSize(NSSize(width: 715, height: 680))
            win.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        }
        return view
    }

    func updateNSView(_ nsView: NSView, context: Context) {
        DispatchQueue.main.async {
            guard let win = nsView.window else { return }
            if !win.styleMask.contains(.resizable) {
                win.styleMask.insert(.resizable)
            }
        }
    }
}
