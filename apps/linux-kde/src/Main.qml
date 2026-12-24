import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ApplicationWindow {
    id: root
    title: "Universal PhotoBackup"
    width: 1100
    height: 740
    property bool tableMode: false

    globalDrawer: Kirigami.GlobalDrawer {
        title: "Devices"
        isMenu: false
        actions: [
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
                text: modelData.name
                icon.name: "smartphone"
                onClicked: bridge.selectDevice(modelData.udid)
            }
        }
    }

    pageStack.initialPage: Kirigami.ScrollablePage {
        title: "Photos"
        actions: [
            Kirigami.Action { text: "Import"; icon.name: "folder-open"; onTriggered: importDialog.open() },
            Kirigami.Action { text: "Verify"; icon.name: "security-high"; onTriggered: bridge.verify() },
            Kirigami.Action { text: "Scan"; icon.name: "view-refresh"; onTriggered: bridge.scan() },
            Kirigami.Action {
                text: bridge.isRunning ? "Pause" : "Start Backup"
                icon.name: bridge.isRunning ? "media-playback-pause" : "media-playback-start"
                onTriggered: bridge.isRunning ? bridge.cancel() : bridge.startBackup()
            },
            Kirigami.Action {
                text: root.tableMode ? "Grid" : "Table"
                icon.name: root.tableMode ? "view-grid" : "view-list-details"
                onTriggered: root.tableMode = !root.tableMode
            }
        ]

        ColumnLayout {
            width: parent.width
            spacing: Kirigami.Units.largeSpacing

            Controls.Label {
                text: bridge.statusLine
                opacity: 0.75
            }

            Kirigami.PlaceholderMessage {
                Layout.fillWidth: true
                visible: bridge.items.length === 0
                icon.name: "smartphone"
                text: "No iPhone Photos Loaded"
                explanation: "Connect an iPhone via USB, choose a locked folder in Settings, and click Scan."
            }

            GridView {
                Layout.fillWidth: true
                Layout.preferredHeight: 520
                visible: !root.tableMode && bridge.items.length > 0
                cellWidth: 164
                cellHeight: 164
                model: bridge.items
                delegate: Kirigami.AbstractCard {
                    width: 156
                    height: 156
                    contentItem: ColumnLayout {
                        Kirigami.Icon { source: "image-x-generic"; Layout.alignment: Qt.AlignHCenter; Layout.preferredWidth: 64; Layout.preferredHeight: 64 }
                        Controls.Label { text: modelData.file_name; elide: Text.ElideMiddle; Layout.fillWidth: true }
                        Controls.Label { text: modelData.status; font.pointSize: 9; opacity: 0.7 }
                    }
                }
            }

            ListView {
                Layout.fillWidth: true
                Layout.preferredHeight: 520
                visible: root.tableMode && bridge.items.length > 0
                model: bridge.items
                delegate: Controls.ItemDelegate {
                    width: ListView.view.width
                    text: modelData.file_name + "  •  " + modelData.size + " B  •  " + modelData.status
                    icon.name: "image-x-generic"
                }
            }
        }
    }

    Kirigami.OverlaySheet {
        id: settingsSheet
        title: "Settings"
        Kirigami.FormLayout {
            RowLayout {
                Kirigami.FormData.label: "Locked Folder:"
                Controls.Label { text: bridge.backupDir.length ? bridge.backupDir : "Not selected" }
                Controls.Button { text: "Choose..."; onClicked: folderDialog.open() }
                Controls.Button { text: "Reveal"; visible: bridge.backupDir.length > 0; onClicked: bridge.revealBackupDir() }
            }
            Controls.Switch { Kirigami.FormData.label: "Auto-Backup on Connect:"; checked: bridge.autoBackup; onToggled: bridge.autoBackup = checked }
            Controls.Switch { Kirigami.FormData.label: "Include Videos:"; checked: bridge.includeVideos; onToggled: bridge.includeVideos = checked }
            Controls.Switch { Kirigami.FormData.label: "Include .AAE Edits:"; checked: bridge.includeAae; onToggled: bridge.includeAae = checked }
            Controls.Switch { Kirigami.FormData.label: "Prune Orphan .AAE:"; checked: bridge.pruneAae; onToggled: bridge.pruneAae = checked }
            Controls.Label {
                Kirigami.FormData.label: "iPhone Tip:"
                text: "Settings → Photos → Transfer to Mac or PC → Keep Originals"
                opacity: 0.75
            }
            RowLayout {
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
                    Controls.Label { text: "Version 0.1.0 • Rust + idevice AFC + BLAKE3"; opacity: 0.75 }
                }
            }
        }
    }

    FolderDialog {
        id: folderDialog
        onAccepted: bridge.backupDir = selectedFolder.toString().replace("file://", "")
    }

    FolderDialog {
        id: importDialog
        onAccepted: bridge.importFolder(selectedFolder)
    }
}
