import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ApplicationWindow {
    id: root
    title: "Universal PhotoBackup"
    width: 1120
    height: 760
    property bool tableMode: false
    property var selectedPaths: ({})
    property int selectedCount: 0

    function togglePathSelection(path) {
        var next = Object.assign({}, selectedPaths)
        if (next[path]) { delete next[path] } else { next[path] = true }
        selectedPaths = next
        selectedCount = Object.keys(next).length
    }

    Shortcut { sequence: "Ctrl+,"; onActivated: settingsSheet.open() }
    Shortcut { sequence: "F5"; onActivated: bridge.scan() }
    Shortcut { sequence: "Ctrl+F"; onActivated: searchField.forceActiveFocus() }

    globalDrawer: Kirigami.GlobalDrawer {
        title: "Devices"
        isMenu: false
        actions: [
            Kirigami.Action {
                text: "Add Backup Folder..."
                icon.name: "folder-add"
                onTriggered: addExistingFolderDialog.open()
            },
            Kirigami.Action {
                text: "Settings"
                icon.name: "configure"
                onTriggered: settingsSheet.open()
            }
        ]
        Repeater {
            model: bridge.devices
            delegate: Controls.ItemDelegate {
                width: parent.width
                onClicked: bridge.selectDevice(modelData.udid)
                contentItem: RowLayout {
                    spacing: Kirigami.Units.smallSpacing
                    Kirigami.Icon {
                        source: modelData.device_class === "iPad" ? "tablet" : "smartphone"
                        Layout.preferredWidth: 20
                        Layout.preferredHeight: 20
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 1
                        Controls.Label {
                            Layout.fillWidth: true
                            text: modelData.name
                            wrapMode: Text.WordWrap
                            maximumLineCount: 2
                            elide: Text.ElideRight
                        }
                        Controls.Label {
                            Layout.fillWidth: true
                            text: modelData.connection === "wifi" ? "Wi-Fi"
                                : (modelData.connection === "offline" ? "Offline" : "USB")
                            font.pointSize: Kirigami.Theme.smallFont.pointSize
                            opacity: 0.7
                        }
                    }
                }
            }
        }
    }

    pageStack.initialPage: Kirigami.Page {
        title: bridge.activeDeviceName
        actions: [
            Kirigami.Action { text: "Import Folder"; icon.name: "folder-open"; enabled: bridge.backupDir.length > 0 && !bridge.isDriveDisconnected; onTriggered: importDialog.open() },
            Kirigami.Action { text: "Import .zip"; icon.name: "application-zip"; enabled: bridge.backupDir.length > 0 && !bridge.isDriveDisconnected; onTriggered: zipDialog.open() },
            Kirigami.Action { text: "Verify"; icon.name: "security-high"; enabled: bridge.backupDir.length > 0 && !bridge.isDriveDisconnected; onTriggered: bridge.verify() },
            Kirigami.Action { text: "Scan"; icon.name: "view-refresh"; enabled: bridge.backupDir.length > 0; onTriggered: bridge.scan() },
            Kirigami.Action {
                text: "Retry Failed (" + bridge.failedCount + ")"
                icon.name: "view-refresh"
                visible: bridge.failedCount > 0 && !bridge.isRunning && !bridge.isOffline && !bridge.isDriveDisconnected && bridge.backupDir.length > 0
                onTriggered: bridge.retryFailed()
            },
            Kirigami.Action {
                text: "Free Phone Space"
                icon.name: "edit-delete"
                visible: bridge.backedUpCount > 0 && !bridge.isRunning && !bridge.isOffline && !bridge.isDriveDisconnected && bridge.backupDir.length > 0
                onTriggered: freeSpaceDialog.open()
            },
            Kirigami.Action {
                text: "Back Up Selected (" + root.selectedCount + ")"
                icon.name: "emblem-ok"
                visible: root.selectedCount > 0 && !bridge.isRunning && !bridge.isOffline && !bridge.isDriveDisconnected && bridge.backupDir.length > 0
                onTriggered: bridge.startBackupSelected(Object.keys(root.selectedPaths))
            },
            Kirigami.Action {
                text: bridge.isCancelling ? "Pausing..." : (bridge.isRunning ? "Pause" : (bridge.isPaused ? "Resume" : "Start Backup"))
                icon.name: bridge.isRunning ? "media-playback-pause" : "media-playback-start"
                enabled: bridge.backupDir.length > 0 && !bridge.isOffline && !bridge.isCancelling && !bridge.isDriveDisconnected
                onTriggered: bridge.isRunning ? bridge.cancel() : bridge.startBackup()
            },
            Kirigami.Action {
                text: root.tableMode ? "Grid" : "Table"
                icon.name: root.tableMode ? "view-grid" : "view-list-details"
                onTriggered: root.tableMode = !root.tableMode
            },
            Kirigami.Action {
                text: "Quick Verify (Newest 200)"
                icon.name: "security-high"
                displayHint: Kirigami.DisplayHint.AlwaysHide
                enabled: bridge.backupDir.length > 0 && !bridge.isDriveDisconnected
                onTriggered: bridge.quickVerify()
            },
            Kirigami.Action {
                text: "Find Near-Duplicates..."
                icon.name: "edit-copy"
                displayHint: Kirigami.DisplayHint.AlwaysHide
                enabled: bridge.backupDir.length > 0
                onTriggered: bridge.findNearDuplicates()
            },
            Kirigami.Action {
                text: "Unreadable Files..."
                icon.name: "dialog-warning"
                displayHint: Kirigami.DisplayHint.AlwaysHide
                enabled: bridge.backupDir.length > 0
                onTriggered: bridge.listSkippedFiles()
            }
        ]

        ColumnLayout {
            anchors.fill: parent
            spacing: Kirigami.Units.largeSpacing

            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing

                RowLayout {
                    visible: bridge.aiEnabled && bridge.aiFacesEnabled && bridge.aiPeople.length > 0 && bridge.backupDir.length > 0
                    spacing: 4
                    Controls.Button {
                        text: "Photos"
                        highlighted: bridge.activeSection === "photos"
                        onClicked: bridge.activeSection = "photos"
                    }
                    Controls.Button {
                        text: "People (" + bridge.aiPeople.length + ")"
                        highlighted: bridge.activeSection === "people"
                        onClicked: bridge.activeSection = "people"
                    }
                }

                Controls.Label {
                    text: bridge.statusLine
                    opacity: 0.75
                    Layout.fillWidth: true
                }

                Controls.ToolButton {
                    visible: bridge.statusIsError
                    icon.name: "edit-copy"
                    text: "Copy Error"
                    onClicked: bridge.copyToClipboard(bridge.statusLine)
                }

                Controls.TextField {
                    id: searchField
                    visible: !(bridge.activeSection === "people" && bridge.selectedPersonClusterId < 0)
                    placeholderText: bridge.aiEnabled && bridge.aiIndexedCount > 0 ? "Search photos or describe scene..." : "Search photos..."
                    Layout.preferredWidth: 190
                    onTextChanged: bridge.searchText = text
                }

                Controls.ComboBox {
                    visible: bridge.activeSection === "photos"
                    model: bridge.isAndroid ? [
                        { text: "All", val: "all" },
                        { text: "Pending", val: "pending" },
                        { text: "Backed Up", val: "backed_up" },
                        { text: "On Disk Only", val: "archived" },
                        { text: "Failed", val: "failed" }
                    ] : [
                        { text: "All", val: "all" },
                        { text: "Pending", val: "pending" },
                        { text: "Backed Up", val: "backed_up" },
                        { text: "On Disk Only", val: "archived" },
                        { text: "Failed", val: "failed" },
                        { text: ".AAE", val: "aae" }
                    ]
                    textRole: "text"
                    onActivated: bridge.filterMode = model[currentIndex].val
                }

                Controls.ComboBox {
                    visible: bridge.activeSection === "photos" && bridge.places.length > 0
                    model: bridge.places
                    textRole: "label"
                    onActivated: bridge.selectedPlace = model[currentIndex].name
                }

                Controls.ComboBox {
                    visible: bridge.activeSection === "photos"
                    model: [
                        { text: "Newest First", val: "newest" },
                        { text: "Oldest First", val: "oldest" },
                        { text: "Name (A–Z)", val: "name" },
                        { text: "Largest First", val: "largest" }
                    ]
                    textRole: "text"
                    onActivated: bridge.sortMode = model[currentIndex].val
                }

                Controls.ComboBox {
                    id: yearJumpCombo
                    visible: bridge.activeSection === "photos" && bridge.availableYears.length > 0
                    model: ["Jump to Year"].concat(bridge.availableYears)
                    onActivated: {
                        if (currentIndex > 0) {
                            var idx = bridge.firstIndexForYear(model[currentIndex])
                            if (idx >= 0) {
                                if (root.tableMode) photoList.positionViewAtIndex(idx, ListView.Beginning)
                                else photoGrid.positionViewAtIndex(idx, GridView.Beginning)
                            }
                            currentIndex = 0
                        }
                    }
                }
            }

            ColumnLayout {
                Layout.fillWidth: true
                spacing: 4
                visible: bridge.isRunning
                Controls.Label {
                    Layout.fillWidth: true
                    text: bridge.statusLine
                    elide: Text.ElideMiddle
                    font.bold: true
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    Controls.ProgressBar {
                        Layout.fillWidth: true
                        from: 0
                        to: 1
                        value: bridge.progressValue
                    }
                    Controls.Label {
                        text: Math.round(bridge.progressValue * 100) + "%"
                        font.bold: true
                    }
                }
            }

            Kirigami.InlineMessage {
                Layout.fillWidth: true
                visible: bridge.showAiPrompt
                type: Kirigami.MessageType.Information
                text: bridge.aiReady
                    ? "This folder has an AI search index (" + bridge.aiIndexedCount + " photos). Enable AI Search here?"
                    : "This folder has an AI search index (" + bridge.aiIndexedCount + " photos). Download ~165 MB models to enable AI Search?"
                actions: [
                    Kirigami.Action {
                        text: bridge.aiReady ? "Enable AI Search" : "Enable & Download"
                        onTriggered: bridge.acceptAiPrompt()
                    },
                    Kirigami.Action {
                        text: "No Thanks"
                        onTriggered: bridge.dismissAiPrompt()
                    }
                ]
            }

            ColumnLayout {
                Layout.fillWidth: true
                spacing: 4
                visible: bridge.aiDownloading || bridge.aiIndexing || bridge.aiNoticeMessage.length > 0 || bridge.showAiUnindexedBar
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    Kirigami.Icon {
                        source: bridge.aiNoticeMessage.length > 0 ? "dialog-warning" : "system-search"
                        Layout.preferredWidth: 16; Layout.preferredHeight: 16
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        text: bridge.aiDownloading ? bridge.aiDownloadDetail
                            : (bridge.aiIndexing ? bridge.aiIndexProgressText
                            : (bridge.aiNoticeMessage.length > 0 ? bridge.aiNoticeMessage
                            : (bridge.aiUnindexedCount + " backed-up item(s) ready for AI indexing")))
                        elide: Text.ElideMiddle
                    }
                    Controls.Button {
                        visible: bridge.aiIndexing
                        text: "Pause"
                        onClicked: bridge.toggleAiIndex()
                    }
                    Controls.Button {
                        visible: bridge.showAiUnindexedBar
                        highlighted: true
                        text: "Index Now"
                        onClicked: bridge.startAiIndexNow()
                    }
                    Controls.Button {
                        visible: bridge.aiNoticeMessage.length > 0
                        text: "Copy Error"
                        icon.name: "edit-copy"
                        onClicked: bridge.copyToClipboard(bridge.aiNoticeMessage)
                    }
                    Controls.Button {
                        visible: bridge.showAiUnindexedBar || bridge.aiNoticeMessage.length > 0
                        text: "Dismiss"
                        onClicked: bridge.aiNoticeMessage.length > 0 ? bridge.dismissAiNotice() : bridge.dismissAiUnindexedBar()
                    }
                }
                Controls.ProgressBar {
                    Layout.fillWidth: true
                    visible: bridge.aiDownloading || bridge.aiIndexing
                    from: 0
                    to: 1
                    value: bridge.aiDownloading ? bridge.aiDownloadFraction : bridge.aiIndexFraction
                }
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing
                visible: bridge.aiEnabled && bridge.aiFacesEnabled && bridge.activeSection === "people" && bridge.selectedPersonClusterId >= 0
                Controls.Button {
                    text: "All People"
                    icon.name: "go-previous"
                    onClicked: bridge.backToPeople()
                }
                Image {
                    visible: bridge.selectedPersonAvatar.length > 0
                    source: bridge.selectedPersonAvatar.length > 0 ? ("file://" + bridge.selectedPersonAvatar) : ""
                    Layout.preferredWidth: 32
                    Layout.preferredHeight: 32
                    fillMode: Image.PreserveAspectCrop
                    asynchronous: true
                }
                Controls.Label {
                    text: bridge.selectedPersonName() || ("Person #" + bridge.selectedPersonClusterId)
                    font.bold: true
                    Layout.fillWidth: true
                }
                Controls.Button {
                    text: "Rename"
                    onClicked: {
                        renamePersonField.text = bridge.selectedPersonName()
                        renamePersonDialog.targetClusterId = bridge.selectedPersonClusterId
                        renamePersonDialog.open()
                    }
                }
                Controls.Button {
                    visible: bridge.aiPeople.length > 1
                    text: "Merge Into..."
                    onClicked: {
                        mergePersonCombo.model = bridge.mergeTargetLabels()
                        mergePersonCombo.currentIndex = 0
                        mergePersonDialog.open()
                    }
                }
                Controls.Button {
                    text: "Hide"
                    onClicked: bridge.hideSelectedPerson()
                }
                Controls.Button {
                    visible: root.selectedCount > 0 && bridge.aiPeople.length > 1
                    text: "Move Selected (" + root.selectedCount + ")..."
                    onClicked: {
                        reassignPhotoCombo.model = bridge.mergeTargetLabels()
                        reassignPhotoCombo.currentIndex = 0
                        reassignPhotoDialog.pendingPaths = Object.keys(root.selectedPaths)
                        reassignPhotoDialog.open()
                    }
                }
                Controls.Button {
                    visible: root.selectedCount > 0
                    text: "Not This Person"
                    onClicked: {
                        bridge.unassignPhotosFromPerson(Object.keys(root.selectedPaths))
                        root.selectedPaths = ({})
                        root.selectedCount = 0
                    }
                }
            }

            ColumnLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                spacing: Kirigami.Units.smallSpacing
                visible: bridge.backupDir.length > 0 && bridge.activeSection === "people" && bridge.selectedPersonClusterId < 0
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    Controls.TextField {
                        placeholderText: "Search people by name or #..."
                        Layout.preferredWidth: 220
                        onTextChanged: bridge.peopleSearch = text
                    }
                    Controls.CheckBox {
                        text: "Show 1-Photo Faces"
                        checked: bridge.peopleShowSingle
                        onToggled: bridge.peopleShowSingle = checked
                    }
                    Item { Layout.fillWidth: true }
                    Controls.Label {
                        text: bridge.peopleCards.length + " of " + bridge.aiPeople.length + " shown"
                        opacity: 0.7
                    }
                }
                GridView {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    clip: true
                    cellWidth: 162
                    cellHeight: 192
                    model: bridge.peopleCards
                    delegate: Kirigami.AbstractCard {
                        width: 152
                        height: 182
                        onClicked: bridge.selectPersonById(modelData.cluster_id)
                        contentItem: ColumnLayout {
                            spacing: 4
                            Item {
                                Layout.fillWidth: true
                                Layout.preferredHeight: 120
                                Image {
                                    anchors.fill: parent
                                    visible: Boolean(modelData.avatar_path)
                                    source: modelData.avatar_path ? ("file://" + modelData.avatar_path) : ""
                                    fillMode: Image.PreserveAspectCrop
                                    asynchronous: true
                                }
                                Kirigami.Icon {
                                    anchors.centerIn: parent
                                    visible: !modelData.avatar_path
                                    source: "user-identity"
                                    width: 48
                                    height: 48
                                }
                            }
                            Controls.Label {
                                text: modelData.display_name
                                elide: Text.ElideRight
                                font.bold: Boolean(modelData.name && modelData.name.length > 0)
                                Layout.fillWidth: true
                            }
                            RowLayout {
                                Layout.fillWidth: true
                                Controls.Label {
                                    text: modelData.photo_count + " photos"
                                    font.pointSize: 9
                                    opacity: 0.7
                                    Layout.fillWidth: true
                                }
                                Controls.ToolButton {
                                    icon.name: "document-edit"
                                    Controls.ToolTip.text: "Rename"
                                    onClicked: {
                                        renamePersonField.text = modelData.name || ""
                                        renamePersonDialog.targetClusterId = modelData.cluster_id
                                        renamePersonDialog.open()
                                    }
                                }
                            }
                        }
                    }
                }
            }

            Kirigami.InlineMessage {
                Layout.fillWidth: true
                visible: bridge.importAlertText.length > 0
                type: Kirigami.MessageType.Warning
                text: bridge.importAlertText
                showCloseButton: true
                actions: [
                    Kirigami.Action {
                        text: "Copy Error"
                        icon.name: "edit-copy"
                        onTriggered: bridge.copyToClipboard(bridge.importAlertText)
                    }
                ]
                onVisibleChanged: if (!visible && bridge.importAlertText.length > 0) bridge.importAlertText = ""
            }

            Kirigami.PlaceholderMessage {
                Layout.fillWidth: true
                visible: bridge.backupDir.length === 0 && bridge.devices.length > 0
                icon.name: "folder-open"
                text: "Choose Backup Folder for " + bridge.activeDeviceName
                explanation: "Each device is locked to its own folder with a portable SQLite index and BLAKE3 deduplication."
                helpfulAction: Kirigami.Action {
                    text: "Choose Folder..."
                    icon.name: "folder-new"
                    onTriggered: folderDialog.open()
                }
            }

            Kirigami.PlaceholderMessage {
                Layout.fillWidth: true
                visible: !(bridge.activeSection === "people" && bridge.selectedPersonClusterId < 0) && bridge.items.length === 0 && (bridge.backupDir.length > 0 || bridge.devices.length === 0)
                icon.name: bridge.isImporting ? "folder-open"
                    : (bridge.isVerifying ? "security-high"
                    : (bridge.isRunning ? "view-refresh"
                    : (bridge.devices.length === 0 ? "smartphone"
                    : (bridge.hasSearchOrPerson ? "system-search" : "smartphone"))))
                text: bridge.isImporting ? "Importing Folders & .zip Archives..."
                    : (bridge.isVerifying ? "Verifying BLAKE3 Hashes..."
                    : (bridge.isRunning ? "Backing Up Photos..."
                    : (bridge.devices.length === 0 ? "No Device or Backup Selected"
                    : (bridge.hasSearchOrPerson ? bridge.emptySearchTitle : "Ready to Scan"))))
                explanation: bridge.isImporting
                    ? "Scanning local files, recovering EXIF dates, checking BLAKE3 hashes for duplicates, and copying into your backup folder."
                    : (bridge.isVerifying ? "Checking local backup files against index.db."
                    : (bridge.isRunning ? "Originals are being transferred and hashed with BLAKE3."
                    : (bridge.hasSearchOrPerson ? bridge.emptySearchSubtitle
                    : "Select a saved backup folder to browse or import folders/.zip files offline, or plug in an iPhone, iPad, or Android phone via USB and click Scan.")))
                helpfulAction: Kirigami.Action {
                    visible: bridge.devices.length === 0 || (bridge.hasSearchOrPerson && bridge.emptySearchCanIndex)
                    text: bridge.devices.length === 0 ? "Add Backup Folder..." : "Index Photos Now"
                    icon.name: bridge.devices.length === 0 ? "folder-add" : "system-search"
                    onTriggered: {
                        if (bridge.devices.length === 0) addExistingFolderDialog.open()
                        else bridge.startAiIndexNow()
                    }
                }
            }

            GridView {
                id: photoGrid
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                visible: !(bridge.activeSection === "people" && bridge.selectedPersonClusterId < 0) && !root.tableMode && bridge.items.length > 0
                cellWidth: 168
                cellHeight: 188
                model: bridge.items
                delegate: Kirigami.AbstractCard {
                    width: 158
                    height: 178
                    onClicked: {
                        bridge.selectItem(index)
                        inspectorSheet.open()
                    }
                    TapHandler {
                        acceptedButtons: Qt.RightButton
                        onTapped: {
                            if (bridge.activeSection === "people" && bridge.selectedPersonClusterId >= 0) {
                                tileContextMenu.targetPath = modelData.remote_path
                                tileContextMenu.popup()
                            }
                        }
                    }
                    contentItem: ColumnLayout {
                        spacing: 4
                        Item {
                            Layout.fillWidth: true
                            Layout.preferredHeight: 100
                            Image {
                                anchors.fill: parent
                                visible: Boolean(modelData.thumb_path)
                                source: modelData.thumb_path ? ("file://" + modelData.thumb_path) : ""
                                fillMode: Image.PreserveAspectCrop
                                asynchronous: true
                            }
                            Kirigami.Icon {
                                anchors.centerIn: parent
                                visible: !modelData.thumb_path
                                source: "image-x-generic"
                                width: 48
                                height: 48
                            }
                        }
                        RowLayout {
                            spacing: 4
                            Controls.CheckBox {
                                checked: Boolean(root.selectedPaths[modelData.remote_path])
                                onToggled: root.togglePathSelection(modelData.remote_path)
                            }
                            Controls.Label { text: modelData.file_name; elide: Text.ElideMiddle; Layout.fillWidth: true }
                        }
                        Controls.Label { text: modelData.status; font.pointSize: 9; opacity: 0.7 }
                    }
                }
            }

            ListView {
                id: photoList
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                visible: !(bridge.activeSection === "people" && bridge.selectedPersonClusterId < 0) && root.tableMode && bridge.items.length > 0
                model: bridge.items
                delegate: Controls.ItemDelegate {
                    width: ListView.view.width
                    text: modelData.file_name + "  •  " + modelData.size + " B  •  " + modelData.status
                    icon.name: "image-x-generic"
                    onClicked: {
                        bridge.selectItem(index)
                        inspectorSheet.open()
                    }
                }
            }
        }
    }

    Kirigami.OverlaySheet {
        id: inspectorSheet
        title: bridge.selectedItem.file_name || "Details"
        ColumnLayout {
            spacing: Kirigami.Units.largeSpacing
            Image {
                visible: Boolean(bridge.selectedItem.dest_name || bridge.selectedItem.thumb_path)
                source: bridge.selectedItem.dest_name && bridge.backupDir
                    ? ("file://" + bridge.backupDir + "/" + bridge.selectedItem.dest_name)
                    : (bridge.selectedItem.thumb_path ? ("file://" + bridge.selectedItem.thumb_path) : "")
                Layout.fillWidth: true
                Layout.preferredWidth: 320
                Layout.maximumHeight: 420
                fillMode: Image.PreserveAspectFit
                asynchronous: true
            }
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: {
                    var base = (bridge.selectedItem.size || 0) + " bytes  •  " + (bridge.selectedItem.status || "")
                    if (bridge.selectedItem.location) {
                        base += "  •  " + bridge.selectedItem.location
                    }
                    var ts = bridge.selectedItem.match_timestamp_ms
                    if (ts !== undefined && ts >= 0) {
                        var secs = Math.floor(ts / 1000)
                        var mm = Math.floor(secs / 60)
                        var ss = secs % 60
                        base += "  •  match @ " + (mm < 10 ? "0" : "") + mm + ":" + (ss < 10 ? "0" : "") + ss
                    }
                    return base
                }
                opacity: 0.75
            }
            ColumnLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    Controls.Button {
                        Layout.fillWidth: true
                        text: "Preview"
                        icon.name: "quickopen"
                        enabled: Boolean(bridge.selectedItem.dest_name)
                        onClicked: bridge.previewSelected()
                    }
                    Controls.Button {
                        Layout.fillWidth: true
                        text: "Reveal"
                        icon.name: "folder-open"
                        enabled: Boolean(bridge.selectedItem.dest_name)
                        onClicked: bridge.revealSelected()
                    }
                }
                Controls.Button {
                    Layout.fillWidth: true
                    visible: bridge.activeSection === "people" && bridge.selectedPersonClusterId >= 0 && bridge.aiPeople.length > 1
                    text: "Move to Person..."
                    icon.name: "user-group-properties"
                    onClicked: {
                        reassignPhotoCombo.model = bridge.mergeTargetLabels()
                        reassignPhotoCombo.currentIndex = 0
                        reassignPhotoDialog.pendingPaths = [bridge.selectedItem.remote_path]
                        reassignPhotoDialog.open()
                        inspectorSheet.close()
                    }
                }
                Controls.Button {
                    Layout.fillWidth: true
                    visible: bridge.activeSection === "people" && bridge.selectedPersonClusterId >= 0
                    text: "Not This Person"
                    icon.name: "list-remove-user"
                    onClicked: {
                        bridge.unassignPhotosFromPerson([bridge.selectedItem.remote_path])
                        inspectorSheet.close()
                    }
                }
                Kirigami.Separator { Layout.fillWidth: true }
                Controls.Button {
                    Layout.fillWidth: true
                    text: "Delete from Disk"
                    icon.name: "edit-delete"
                    enabled: Boolean(bridge.selectedItem.dest_name)
                    onClicked: {
                        bridge.deleteSelected()
                        inspectorSheet.close()
                    }
                }
                Kirigami.Separator { Layout.fillWidth: true }
                Controls.Label {
                    text: "Metadata"
                    font.bold: true
                    font.pointSize: Kirigami.Theme.smallFont.pointSize
                    opacity: 0.75
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    font.pointSize: Kirigami.Theme.smallFont.pointSize
                    text: {
                        var lines = []
                        var mt = bridge.selectedItem.mtime_secs || 0
                        if (mt > 0) {
                            lines.push("Date: " + new Date(mt * 1000).toLocaleString())
                        }
                        var fn = bridge.selectedItem.file_name || ""
                        var dot = fn.lastIndexOf(".")
                        if (dot >= 0 && dot + 1 < fn.length) {
                            lines.push("Type: " + fn.substring(dot + 1).toUpperCase())
                        }
                        lines.push("Size: " + (bridge.selectedItem.size || 0) + " bytes")
                        lines.push("Status: " + (bridge.selectedItem.status || ""))
                        if (bridge.selectedItem.location) {
                            lines.push("Location: " + bridge.selectedItem.location)
                        }
                        if (bridge.selectedItem.dest_name) {
                            lines.push("Path: " + bridge.selectedItem.dest_name)
                        }
                        return lines.join("\n")
                    }
                }
            }
        }
    }

    Controls.Dialog {
        id: packSwitchDialog
        title: "Switch AI Model Pack?"
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        visible: bridge.pendingPackSwitch.length > 0
        Controls.Label {
            wrapMode: Text.Wrap
            text: "Switching AI model pack will clear this folder's existing AI index and face clusters so vectors never mix. You can re-index right after."
        }
        onAccepted: bridge.confirmPackSwitch()
        onRejected: bridge.cancelPackSwitch()
    }

    Kirigami.OverlaySheet {
        id: settingsSheet
        title: "Settings"
        ColumnLayout {
            spacing: Kirigami.Units.largeSpacing
            Controls.TabBar {
                id: settingsTabBar
                Layout.fillWidth: true
                Controls.TabButton { text: "Devices" }
                Controls.TabButton { text: "General" }
                Controls.TabButton { text: "AI" }
                Controls.TabButton { text: "About" }
            }
        Kirigami.FormLayout {
            Layout.fillWidth: true
            RowLayout {
                visible: settingsTabBar.currentIndex === 0
                Kirigami.FormData.label: "Locked Folder:"
                Controls.Label { text: bridge.backupDir.length ? bridge.backupDir : "Not selected" }
                Controls.Button { text: "Choose..."; onClicked: folderDialog.open() }
                Controls.Button { text: "Reveal"; visible: bridge.backupDir.length > 0; onClicked: bridge.revealBackupDir() }
                Controls.Button {
                    text: "Remove..."
                    visible: bridge.backupDir.length > 0
                    onClicked: removeFolderDialog.open()
                }
            }
            Controls.Switch { visible: settingsTabBar.currentIndex === 0; Kirigami.FormData.label: "Auto-Backup on Connect:"; checked: bridge.autoBackup; onToggled: bridge.autoBackup = checked }
            Controls.Switch { visible: settingsTabBar.currentIndex === 0; Kirigami.FormData.label: "Include Videos:"; checked: bridge.includeVideos; onToggled: bridge.includeVideos = checked }
            Controls.Switch { visible: settingsTabBar.currentIndex === 0 && !bridge.isAndroid; Kirigami.FormData.label: "Include .AAE Edits:"; checked: bridge.includeAae; onToggled: bridge.includeAae = checked }
            Controls.Switch { visible: settingsTabBar.currentIndex === 0 && !bridge.isAndroid; Kirigami.FormData.label: "Prune Orphan .AAE:"; checked: bridge.pruneAae; onToggled: bridge.pruneAae = checked }
            Controls.Switch { visible: settingsTabBar.currentIndex === 0; Kirigami.FormData.label: "Date Prefix (YYYY-MM-DD_):"; checked: bridge.datePrefix; onToggled: bridge.datePrefix = checked }
            Controls.Switch { visible: settingsTabBar.currentIndex === 0; Kirigami.FormData.label: "Organize by Month (YYYY/MM/):"; checked: bridge.organizeByMonth; onToggled: bridge.organizeByMonth = checked }
            Controls.Button {
                visible: settingsTabBar.currentIndex === 0
                Kirigami.FormData.label: "Existing Files:"
                text: "Reorganize Existing Files"
                enabled: bridge.backupDir.length > 0
                onClicked: bridge.migrateLayout()
            }
            Controls.Switch { visible: settingsTabBar.currentIndex === 1; Kirigami.FormData.label: "Allow Wi-Fi Sync (Experimental):"; checked: bridge.allowWifi; onToggled: bridge.allowWifi = checked }
            Controls.Switch { visible: settingsTabBar.currentIndex === 2; Kirigami.FormData.label: "Enable On-Device AI Search:"; checked: bridge.aiEnabled; onToggled: bridge.aiEnabled = checked }
            Controls.ComboBox {
                visible: settingsTabBar.currentIndex === 2
                Kirigami.FormData.label: "AI Model Pack:"
                model: ["Light / Fast (~128 MB)", "Accurate (~432 MB)", "Ultra (~823 MB)"]
                currentIndex: bridge.aiPackId === "ultra" ? 2 : (bridge.aiPackId === "accurate" ? 1 : 0)
                onActivated: bridge.requestPackSwitch(currentIndex === 2 ? "ultra" : (currentIndex === 1 ? "accurate" : "light"))
            }
            Controls.Switch { visible: settingsTabBar.currentIndex === 2; Kirigami.FormData.label: "Detect Faces & People:"; checked: bridge.aiFacesEnabled; onToggled: bridge.aiFacesEnabled = checked }
            Controls.Switch { visible: settingsTabBar.currentIndex === 2; Kirigami.FormData.label: "Index Video Keyframes:"; checked: bridge.aiVideosEnabled; onToggled: bridge.aiVideosEnabled = checked }
            Controls.Label {
                visible: settingsTabBar.currentIndex === 2
                Kirigami.FormData.label: "AI Models:"
                text: bridge.aiModelsText
                opacity: 0.75
            }
            Controls.ProgressBar {
                visible: settingsTabBar.currentIndex === 2 && bridge.aiDownloading
                Kirigami.FormData.label: "Download:"
                from: 0
                to: 1
                value: bridge.aiDownloadFraction
                Layout.fillWidth: true
            }
            Controls.Label {
                visible: settingsTabBar.currentIndex === 2
                Kirigami.FormData.label: "Folder AI Index:"
                text: bridge.aiFolderText
                opacity: 0.75
            }
            RowLayout {
                visible: settingsTabBar.currentIndex === 2
                Kirigami.FormData.label: "AI Controls:"
                spacing: Kirigami.Units.smallSpacing
                Controls.Button {
                    text: bridge.aiIndexing ? "Pause Indexing" : "Index Photos Now"
                    enabled: bridge.backupDir.length > 0 && bridge.aiEnabled && bridge.aiReady
                    onClicked: bridge.toggleAiIndex()
                }
                Controls.Button {
                    text: "Remove Index"
                    enabled: bridge.backupDir.length > 0 && bridge.aiHasIndex
                    onClicked: bridge.clearAiIndex()
                }
                Controls.Button {
                    text: bridge.unusedPackLabel
                    visible: bridge.unusedPackLabel.length > 0
                    onClicked: bridge.removeUnusedPack()
                }
                Controls.Button {
                    text: "Delete Models"
                    enabled: bridge.aiHasModels
                    onClicked: bridge.deleteAiModels()
                }
            }
            Controls.Label {
                visible: settingsTabBar.currentIndex === 3
                Kirigami.FormData.label: "Summary:"
                text: bridge.summaryLine.length ? bridge.summaryLine : "No duplicate savings recorded yet"
                opacity: 0.75
            }
            Controls.Label {
                visible: settingsTabBar.currentIndex === 3
                Kirigami.FormData.label: "iPhone Tip:"
                text: "Settings → Photos → Transfer to Mac or PC → Keep Originals"
                opacity: 0.75
            }
            Controls.Label {
                visible: settingsTabBar.currentIndex === 3
                Kirigami.FormData.label: "Android Tip:"
                text: "Plug in via USB and choose File Transfer / MTP (no USB Debugging needed)"
                opacity: 0.75
            }
            RowLayout {
                visible: settingsTabBar.currentIndex === 3
                Kirigami.FormData.label: "About:"
                spacing: Kirigami.Units.largeSpacing
                Image {
                    source: "qrc:/assets/icon.svg"
                    Layout.preferredWidth: 56
                    Layout.preferredHeight: 56
                    sourceSize: Qt.size(56, 56)
                    fillMode: Image.PreserveAspectFit
                }
                ColumnLayout {
                    spacing: 2
                    Controls.Label { text: "Universal PhotoBackup"; font.bold: true }
                    Controls.Label { text: "Version " + bridge.appVersion + " • Rust + idevice AFC + BLAKE3"; opacity: 0.75 }
                }
            }
            RowLayout {
                visible: settingsTabBar.currentIndex === 3
                Kirigami.FormData.label: "Updates:"
                spacing: Kirigami.Units.smallSpacing
                Controls.Button {
                    text: bridge.updateChecking ? "Checking..." : "Check for Updates"
                    enabled: !bridge.updateChecking && !bridge.updateDownloading
                    onClicked: bridge.checkForUpdates()
                }
                Controls.Button {
                    text: "Update to v" + bridge.updateLatestVersion + " & Relaunch"
                    visible: bridge.updateCanInstall
                    highlighted: true
                    onClicked: bridge.installUpdate()
                }
            }
            Controls.ProgressBar {
                visible: settingsTabBar.currentIndex === 3 && bridge.updateDownloading
                Kirigami.FormData.label: "Progress:"
                from: 0
                to: 1
                value: bridge.updateProgress
                Layout.fillWidth: true
            }
            Controls.Label {
                visible: settingsTabBar.currentIndex === 3 && bridge.updateStatusText.length > 0
                Kirigami.FormData.label: "Status:"
                text: bridge.updateStatusText
                wrapMode: Text.Wrap
                Layout.fillWidth: true
                opacity: 0.75
            }
            Controls.Label {
                visible: settingsTabBar.currentIndex === 3 && bridge.updateAvailable && bridge.updateReleaseNotes.length > 0
                Kirigami.FormData.label: "Changes:"
                text: bridge.updateReleaseNotes
                wrapMode: Text.Wrap
                Layout.fillWidth: true
                opacity: 0.75
            }
        }
        }
    }

    FolderDialog {
        id: addExistingFolderDialog
        onAccepted: bridge.addExistingBackupFolder(selectedFolder)
    }

    Controls.Dialog {
        id: removeFolderDialog
        title: "Remove Backup Folder from List?"
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        modal: true
        anchors.centerIn: parent
        Controls.Label {
            Layout.maximumWidth: 360
            text: "Removes this folder from the list only. Your files stay on disk and you can add it back anytime."
            wrapMode: Text.WordWrap
        }
        onAccepted: {
            settingsSheet.close()
            bridge.removeActiveBackupFolder()
        }
    }

    FolderDialog {
        id: folderDialog
        onAccepted: bridge.backupDir = selectedFolder.toString().replace("file://", "")
    }

    FolderDialog {
        id: importDialog
        onAccepted: {
            importSourceDialog.pendingUrl = selectedFolder
            importSourceDialog.open()
        }
    }

    Controls.Dialog {
        id: importSourceDialog
        property url pendingUrl
        title: "Keep or delete imported source after verification?"
        modal: true
        anchors.centerIn: parent
        standardButtons: Controls.Dialog.Cancel
        ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                Layout.maximumWidth: 380
                text: "If you choose Delete Verified Originals, loose media files are deleted after BLAKE3 verification, and each .zip archive is deleted only if 100% of its media passes with 0 failures and no non-media files inside."
                wrapMode: Text.WordWrap
            }
            RowLayout {
                Controls.Button {
                    text: "Keep Source Files"
                    highlighted: true
                    onClicked: {
                        importSourceDialog.close()
                        bridge.importFolder(importSourceDialog.pendingUrl, false)
                    }
                }
                Controls.Button {
                    text: "Delete Verified Originals"
                    onClicked: {
                        importSourceDialog.close()
                        bridge.importFolder(importSourceDialog.pendingUrl, true)
                    }
                }
            }
        }
    }

    FileDialog {
        id: zipDialog
        nameFilters: ["Zip archives (*.zip)"]
        onAccepted: {
            importSourceDialog.pendingUrl = selectedFile
            importSourceDialog.open()
        }
    }

    Controls.Dialog {
        id: freeSpaceDialog
        title: "Free space on " + bridge.activeDeviceName + "?"
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        modal: true
        anchors.centerIn: parent
        Controls.Label {
            text: "Verifies local BLAKE3 hashes for " + bridge.backedUpCount + " backed-up items, then removes originals from your device. Local backups stay untouched."
            wrapMode: Text.WordWrap
        }
        onAccepted: bridge.freePhoneSpace()
    }

    Controls.Dialog {
        id: renamePersonDialog
        property var targetClusterId: -1
        title: "Rename Person"
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        modal: true
        anchors.centerIn: parent
        ColumnLayout {
            Controls.TextField {
                id: renamePersonField
                Layout.minimumWidth: 260
                placeholderText: "Person name"
            }
        }
        onAccepted: {
            if (targetClusterId >= 0) bridge.renamePersonById(targetClusterId, renamePersonField.text)
            else bridge.renameSelectedPerson(renamePersonField.text)
        }
    }

    Controls.Dialog {
        id: reassignPhotoDialog
        property var pendingPaths: []
        title: "Move Photo(s) To Person"
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        modal: true
        anchors.centerIn: parent
        ColumnLayout {
            Controls.Label { text: "Reassign selected face detections to:" }
            Controls.ComboBox {
                id: reassignPhotoCombo
                Layout.minimumWidth: 260
            }
        }
        onAccepted: bridge.reassignPhotosPersonAt(reassignPhotoCombo.currentIndex, pendingPaths)
    }

    Controls.Dialog {
        id: mergePersonDialog
        title: "Merge Person Into"
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        modal: true
        anchors.centerIn: parent
        ColumnLayout {
            Controls.Label { text: "Combine all face detections into:" }
            Controls.ComboBox {
                id: mergePersonCombo
                Layout.minimumWidth: 260
            }
        }
        onAccepted: bridge.mergeSelectedPersonAt(mergePersonCombo.currentIndex)
    }

    Controls.Menu {
        id: tileContextMenu
        property string targetPath: ""
        Controls.MenuItem {
            text: "Move to Another Person..."
            enabled: bridge.aiPeople.length > 1
            onTriggered: {
                reassignPhotoCombo.model = bridge.mergeTargetLabels()
                reassignPhotoCombo.currentIndex = 0
                reassignPhotoDialog.pendingPaths = [tileContextMenu.targetPath]
                reassignPhotoDialog.open()
            }
        }
        Controls.MenuItem {
            text: "Not This Person"
            onTriggered: bridge.unassignPhotosFromPerson([tileContextMenu.targetPath])
        }
    }
}
