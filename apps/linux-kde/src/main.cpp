#include <QCoreApplication>
#include <QDesktopServices>
#include <QDir>
#include <QElapsedTimer>
#include <QFile>
#include <QFileInfo>
#include <QGuiApplication>
#include <QHash>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QProcess>
#include <QQmlApplicationEngine>
#include <QQmlContext>
#include <QQuickStyle>
#include <QSet>
#include <QStandardPaths>
#include <QTimer>
#include <QUrl>
#include <QVariantList>
#include <QVariantMap>
#include <algorithm>

class WorkerBridge : public QObject {
    Q_OBJECT
    Q_PROPERTY(QVariantList devices READ devices NOTIFY devicesChanged)
    Q_PROPERTY(QString activeDeviceName READ activeDeviceName NOTIFY settingsChanged)
    Q_PROPERTY(QVariantList items READ filteredItems NOTIFY itemsChanged)
    Q_PROPERTY(QVariantMap selectedItem READ selectedItem NOTIFY selectedItemChanged)
    Q_PROPERTY(QString statusLine READ statusLine NOTIFY statusChanged)
    Q_PROPERTY(QString summaryLine READ summaryLine NOTIFY statusChanged)
    Q_PROPERTY(QString importAlertText READ importAlertText WRITE setImportAlertText NOTIFY statusChanged)
    Q_PROPERTY(int failedCount READ failedCount NOTIFY itemsChanged)
    Q_PROPERTY(int backedUpCount READ backedUpCount NOTIFY itemsChanged)
    Q_PROPERTY(bool isRunning READ isRunning NOTIFY runningChanged)
    Q_PROPERTY(bool isVerifying READ isVerifying NOTIFY runningChanged)
    Q_PROPERTY(bool isImporting READ isImporting NOTIFY runningChanged)
    Q_PROPERTY(bool isCancelling READ isCancelling NOTIFY runningChanged)
    Q_PROPERTY(bool isPaused READ isPaused NOTIFY runningChanged)
    Q_PROPERTY(bool isOffline READ isOffline NOTIFY settingsChanged)
    Q_PROPERTY(bool isDriveDisconnected READ isDriveDisconnected NOTIFY settingsChanged)
    Q_PROPERTY(bool isAndroid READ isAndroid NOTIFY settingsChanged)
    Q_PROPERTY(double progressValue READ progressValue NOTIFY progressChanged)
    Q_PROPERTY(QString filterMode READ filterMode WRITE setFilterMode NOTIFY filterChanged)
    Q_PROPERTY(QString searchText READ searchText WRITE setSearchText NOTIFY filterChanged)
    Q_PROPERTY(QString backupDir READ backupDir WRITE setBackupDir NOTIFY settingsChanged)
    Q_PROPERTY(bool autoBackup READ autoBackup WRITE setAutoBackup NOTIFY settingsChanged)
    Q_PROPERTY(bool includeVideos READ includeVideos WRITE setIncludeVideos NOTIFY settingsChanged)
    Q_PROPERTY(bool includeAae READ includeAae WRITE setIncludeAae NOTIFY settingsChanged)
    Q_PROPERTY(bool pruneAae READ pruneAae WRITE setPruneAae NOTIFY settingsChanged)
    Q_PROPERTY(bool datePrefix READ datePrefix WRITE setDatePrefix NOTIFY settingsChanged)
    Q_PROPERTY(bool organizeByMonth READ organizeByMonth WRITE setOrganizeByMonth NOTIFY settingsChanged)
    Q_PROPERTY(bool allowWifi READ allowWifi WRITE setAllowWifi NOTIFY settingsChanged)
    Q_PROPERTY(bool aiEnabled READ aiEnabled WRITE setAiEnabled NOTIFY aiChanged)
    Q_PROPERTY(bool aiReady READ aiReady NOTIFY aiChanged)
    Q_PROPERTY(bool showAiPrompt READ showAiPrompt NOTIFY aiChanged)
    Q_PROPERTY(bool aiDownloading READ aiDownloading NOTIFY aiChanged)
    Q_PROPERTY(bool aiIndexing READ aiIndexing NOTIFY aiChanged)
    Q_PROPERTY(bool aiHasIndex READ aiHasIndex NOTIFY aiChanged)
    Q_PROPERTY(bool aiHasModels READ aiHasModels NOTIFY aiChanged)
    Q_PROPERTY(int aiIndexedCount READ aiIndexedCount NOTIFY aiChanged)
    Q_PROPERTY(QString aiModelsText READ aiModelsText NOTIFY aiChanged)
    Q_PROPERTY(QString aiFolderText READ aiFolderText NOTIFY aiChanged)

public:
    explicit WorkerBridge(QObject* parent = nullptr) : QObject(parent) {
        loadConfigs();
        connect(&worker_, &QProcess::readyReadStandardOutput, this, [this]() {
            while (worker_.canReadLine()) {
                auto doc = QJsonDocument::fromJson(worker_.readLine().trimmed());
                if (doc.isObject()) handleEvent(doc.object());
            }
        });
        worker_.start(workerBinary());
        aiSearchTimer_.setSingleShot(true);
        aiSearchTimer_.setInterval(220);
        connect(&aiSearchTimer_, &QTimer::timeout, this, [this]() {
            const QString q = searchText_.trimmed();
            if (aiEnabled_ && aiReady_ && aiIndexedCount_ > 0 && q.size() >= 2
                && !activeUdid_.isEmpty() && !backupDir_.isEmpty()) {
                send({{"type", "ai_search"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"query", q}, {"limit", 200}});
            }
        });
        send({{"type", "ai_status"}, {"udid", "global"}});
        refreshDevices();

        pollTimer_.setInterval(2500);
        connect(&pollTimer_, &QTimer::timeout, this, &WorkerBridge::refreshDevices);
        pollTimer_.start();
    }

    ~WorkerBridge() override {
        if (worker_.state() != QProcess::NotRunning) {
            worker_.write("{\"type\":\"shutdown\"}\n");
            worker_.waitForFinished(500);
            worker_.kill();
        }
    }

    QVariantList devices() const { return devices_; }
    QString activeDeviceName() const {
        for (const auto& v : devices_) {
            const QVariantMap m = v.toMap();
            if (m["udid"].toString() == activeUdid_) return m["name"].toString();
        }
        return QStringLiteral("Photos");
    }
    QVariantList filteredItems() const { return filteredItems_; }
    QVariantMap selectedItem() const { return selectedItem_; }
    QString statusLine() const { return statusLine_; }
    QString summaryLine() const { return summaryLine_; }
    QString importAlertText() const { return importAlertText_; }
    void setImportAlertText(const QString& t) { importAlertText_ = t; emit statusChanged(); }
    int failedCount() const {
        int c = 0;
        for (const auto& v : items_) {
            if (v.toMap()["status"].toString() == "failed") c++;
        }
        return c;
    }
    int backedUpCount() const {
        int c = 0;
        for (const auto& v : items_) {
            const QVariantMap m = v.toMap();
            if (m["status"].toString() == "backed_up" && !m["file_name"].toString().endsWith(".aae", Qt::CaseInsensitive)) c++;
        }
        return c;
    }
    bool isRunning() const { return isRunning_; }
    bool isVerifying() const { return isVerifying_; }
    bool isImporting() const { return isImporting_; }
    bool isCancelling() const { return isCancelling_; }
    bool isPaused() const { return isPaused_; }
    bool isDriveDisconnected() const { return isDriveDisconnected_; }
    bool isOffline() const {
        for (const auto& v : devices_) {
            const QVariantMap m = v.toMap();
            if (m["udid"].toString() == activeUdid_) {
                return m["connection"].toString() == "offline";
            }
        }
        return false;
    }
    bool isAndroid() const {
        if (activeUdid_.startsWith(QStringLiteral("android:"))) return true;
        for (const auto& v : devices_) {
            const QVariantMap m = v.toMap();
            if (m["udid"].toString() == activeUdid_) {
                return m["platform"].toString().compare(QStringLiteral("android"), Qt::CaseInsensitive) == 0
                    || m["device_class"].toString().compare(QStringLiteral("android"), Qt::CaseInsensitive) == 0;
            }
        }
        return false;
    }
    double progressValue() const { return progressValue_; }
    QString filterMode() const { return filterMode_; }
    QString searchText() const { return searchText_; }
    QString backupDir() const { return backupDir_; }
    bool autoBackup() const { return autoBackup_; }
    bool includeVideos() const { return includeVideos_; }
    bool includeAae() const { return includeAae_; }
    bool pruneAae() const { return pruneAae_; }
    bool datePrefix() const { return datePrefix_; }
    bool organizeByMonth() const { return organizeByMonth_; }
    bool allowWifi() const { return allowWifi_; }
    bool aiEnabled() const { return aiEnabled_; }
    bool aiReady() const { return aiReady_; }
    bool showAiPrompt() const {
        return !aiEnabled_ && !aiPromptDismissed_ && !aiDownloading_
            && (aiIndexedCount_ > 0 || aiDbBytes_ > 0);
    }
    bool aiDownloading() const { return aiDownloading_; }
    bool aiIndexing() const { return aiIndexing_; }
    bool aiHasIndex() const { return aiDbBytes_ > 0 || aiIndexedCount_ > 0; }
    bool aiHasModels() const { return aiReady_ || aiModelsBytes_ > 0; }
    int aiIndexedCount() const { return aiIndexedCount_; }
    QString aiModelsText() const {
        if (aiDownloading_) return aiDownloadDetail_.isEmpty() ? QStringLiteral("Downloading...") : aiDownloadDetail_;
        if (aiReady_) return QString("Models ready (%1 MB)").arg(aiModelsBytes_ / (1024.0 * 1024.0), 0, 'f', 1);
        return QStringLiteral("Models not downloaded (~150 MB when enabled)");
    }
    QString aiFolderText() const {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return QStringLiteral("Select or add a locked backup folder first");
        if (aiDbBytes_ > 0) {
            return QString("%1 / %2 photos (%3 MB index)").arg(aiIndexedCount_).arg(aiTotalCount_).arg(aiDbBytes_ / (1024.0 * 1024.0), 0, 'f', 1);
        }
        return QString("%1 / %2 photos indexed").arg(aiIndexedCount_).arg(aiTotalCount_);
    }

    void setFilterMode(const QString& m) { filterMode_ = m; emit filterChanged(); rebuildFiltered(); }
    void setSearchText(const QString& q) {
        searchText_ = q;
        emit filterChanged();
        const QString trimmed = q.trimmed();
        if (!aiEnabled_ || !aiReady_ || aiIndexedCount_ == 0 || trimmed.size() < 2) {
            aiSearchTimer_.stop();
            aiSearchQuery_.clear();
            aiSearchScores_.clear();
        } else {
            aiSearchTimer_.start();
        }
        rebuildFiltered();
    }

    void setAiEnabled(bool v) {
        aiEnabled_ = v;
        saveAiPref(v);
        if (v) {
            aiPromptDismissed_ = false;
            saveAiDismissed(false);
            if (!aiReady_) {
                aiDownloading_ = true;
                aiDownloadDetail_ = QStringLiteral("Starting download...");
                QJsonObject cmd{{"type", "ai_download_models"}, {"udid", activeUdid_.isEmpty() ? QStringLiteral("global") : activeUdid_}};
                if (!backupDir_.isEmpty()) cmd["backup_dir"] = backupDir_;
                send(cmd);
            }
        } else {
            aiSearchTimer_.stop();
            aiIndexing_ = false;
            aiSearchQuery_.clear();
            aiSearchScores_.clear();
            send({{"type", "ai_pause_index"}, {"udid", activeUdid_.isEmpty() ? QStringLiteral("global") : activeUdid_}});
            rebuildFiltered();
        }
        emit aiChanged();
    }

    void setBackupDir(const QString& v) {
        if (v.isEmpty() || activeUdid_.isEmpty()) return;
        const QString udid = activeUdid_;
        auto* lock = new QProcess(this);
        connect(lock, qOverload<int, QProcess::ExitStatus>(&QProcess::finished), this,
                [this, lock, v, udid](int exitCode, QProcess::ExitStatus) {
                    const QString err = QString::fromUtf8(lock->readAllStandardError()).trimmed();
                    lock->deleteLater();
                    if (exitCode != 0) {
                        statusLine_ = err.isEmpty() ? QStringLiteral("Folder is locked to a different device") : err;
                        emit statusChanged();
                        return;
                    }
                    if (activeUdid_ != udid) return;
                    backupDir_ = v;
                    saveActiveConfig();
                    emit settingsChanged();
                    scan();
                });
        lock->start(workerBinary(), {"--lock-folder", v, udid});
    }
    void setAutoBackup(bool v) { autoBackup_ = v; saveActiveConfig(); emit settingsChanged(); }
    void setIncludeVideos(bool v) { includeVideos_ = v; saveActiveConfig(); emit settingsChanged(); scan(); }
    void setIncludeAae(bool v) { includeAae_ = v; saveActiveConfig(); emit settingsChanged(); scan(); }
    void setPruneAae(bool v) { pruneAae_ = v; saveActiveConfig(); emit settingsChanged(); }
    void setDatePrefix(bool v) { datePrefix_ = v; saveActiveConfig(); emit settingsChanged(); }
    void setOrganizeByMonth(bool v) { organizeByMonth_ = v; saveActiveConfig(); emit settingsChanged(); }
    void setAllowWifi(bool v) { allowWifi_ = v; emit settingsChanged(); refreshDevices(); }

    Q_INVOKABLE void refreshDevices() {
        if (devicePollProc_ && devicePollProc_->state() != QProcess::NotRunning) return;
        devicePollProc_ = new QProcess(this);
        connect(devicePollProc_, qOverload<int, QProcess::ExitStatus>(&QProcess::finished), this, [this](int, QProcess::ExitStatus) {
            const QByteArray out = devicePollProc_->readAllStandardOutput();
            devicePollProc_->deleteLater();
            devicePollProc_ = nullptr;
            auto arr = QJsonDocument::fromJson(out).array();
            QVariantList next;
            QSet<QString> liveIds;
            bool cfgDirty = false;
            for (const auto& v : arr) {
                QVariantMap m = v.toObject().toVariantMap();
                const QString udid = m["udid"].toString();
                liveIds.insert(udid);
                next.append(m);
                if (configs_.contains(udid)) {
                    QJsonObject obj = configs_[udid].toObject();
                    if (obj["device_name"].toString() != m["name"].toString()
                        || obj["device_class"].toString() != m["device_class"].toString()
                        || obj["platform"].toString() != m["platform"].toString()) {
                        obj["device_name"] = m["name"].toString();
                        obj["device_class"] = m["device_class"].toString();
                        obj["platform"] = m["platform"].toString();
                        configs_[udid] = obj;
                        cfgDirty = true;
                    }
                }
            }
            if (cfgDirty) {
                QFile f(configPath());
                if (f.open(QIODevice::WriteOnly)) f.write(QJsonDocument(configs_).toJson());
            }
            for (auto it = configs_.constBegin(); it != configs_.constEnd(); ++it) {
                const QString udid = it.key();
                const QJsonObject obj = it.value().toObject();
                const QString bdir = obj["backup_dir"].toString();
                if (!bdir.isEmpty() && !liveIds.contains(udid)) {
                    QVariantMap m;
                    const bool isAnd = obj["platform"].toString().compare(QStringLiteral("android"), Qt::CaseInsensitive) == 0
                        || udid.startsWith(QStringLiteral("android:"));
                    m["udid"] = udid;
                    m["device_id"] = 0;
                    const QString fallbackName = QDir(bdir).dirName();
                    m["name"] = obj["device_name"].toString().isEmpty() ? fallbackName : obj["device_name"].toString();
                    m["device_class"] = obj["device_class"].toString().isEmpty() ? (isAnd ? QStringLiteral("Android") : QStringLiteral("iPhone")) : obj["device_class"].toString();
                    m["platform"] = obj["platform"].toString().isEmpty() ? (isAnd ? QStringLiteral("android") : QStringLiteral("ios")) : obj["platform"].toString();
                    m["connection"] = QStringLiteral("offline");
                    next.append(m);
                }
            }
            if (next != devices_) {
                const bool wasOffline = isOffline();
                devices_ = next;
                emit devicesChanged();
                emit settingsChanged();
                if (activeUdid_.isEmpty() && !devices_.isEmpty()) {
                    selectDevice(devices_.first().toMap()["udid"].toString());
                } else if (wasOffline && !isOffline()) {
                    scan();
                }
            } else if (isDriveDisconnected_ && !backupDir_.isEmpty() && QFileInfo::exists(backupDir_)) {
                scan();
            }
        });
        QStringList args{"--list-devices"};
        if (allowWifi_) args.append("--allow-wifi");
        devicePollProc_->start(workerBinary(), args);
    }

    Q_INVOKABLE void selectDevice(const QString& udid) {
        activeUdid_ = udid;
        items_.clear();
        filteredItems_.clear();
        selectedItem_.clear();
        applyConfigFor(udid);
        emit itemsChanged();
        emit selectedItemChanged();
        emit settingsChanged();
        scan();
    }

    Q_INVOKABLE void addExistingBackupFolder(const QUrl& folderUrl) {
        const QString dirPath = folderUrl.toLocalFile();
        if (dirPath.isEmpty()) return;
        QString udidPath = QDir(dirPath).filePath(QStringLiteral(".uphotobackup/udid"));
        if (!QFile::exists(udidPath)) {
            udidPath = QDir(dirPath).filePath(QStringLiteral(".iphone-backup/udid"));
        }
        QFile udidFile(udidPath);
        if (!udidFile.open(QIODevice::ReadOnly)) {
            importAlertText_ = QStringLiteral("Selected folder does not contain .uphotobackup/udid. Plug in a device and click Choose Folder instead.");
            emit statusChanged();
            return;
        }
        const QString udid = QString::fromUtf8(udidFile.readAll()).trimmed();
        if (udid.isEmpty() || udid.contains('/') || udid.contains('\\')) {
            importAlertText_ = QStringLiteral("Invalid UDID inside .uphotobackup/udid.");
            emit statusChanged();
            return;
        }

        const bool isAnd = udid.startsWith(QStringLiteral("android:"));
        QString devName = QDir(dirPath).dirName();
        QString devClass = isAnd ? QStringLiteral("Android") : QStringLiteral("iPhone");
        QString devPlatform = isAnd ? QStringLiteral("android") : QStringLiteral("ios");
        bool livePresent = false;
        for (const auto& v : devices_) {
            const QVariantMap m = v.toMap();
            if (m["udid"].toString() == udid) {
                devName = m["name"].toString();
                devClass = m["device_class"].toString();
                devPlatform = m["platform"].toString();
                livePresent = true;
                break;
            }
        }

        QJsonObject obj = configs_.value(udid).toObject();
        obj["backup_dir"] = dirPath;
        if (obj["device_name"].toString().isEmpty()) obj["device_name"] = devName;
        if (obj["device_class"].toString().isEmpty()) obj["device_class"] = devClass;
        if (obj["platform"].toString().isEmpty()) obj["platform"] = devPlatform;
        configs_[udid] = obj;
        QFile f(configPath());
        if (f.open(QIODevice::WriteOnly)) f.write(QJsonDocument(configs_).toJson());

        if (!livePresent) {
            QVariantMap m;
            m["udid"] = udid;
            m["device_id"] = 0;
            m["name"] = obj["device_name"].toString();
            m["device_class"] = obj["device_class"].toString();
            m["platform"] = obj["platform"].toString();
            m["connection"] = QStringLiteral("offline");
            devices_.append(m);
            emit devicesChanged();
        }
        selectDevice(udid);
    }

    Q_INVOKABLE void removeActiveBackupFolder() {
        removeBackupFolder(activeUdid_);
    }

    Q_INVOKABLE void removeBackupFolder(const QString& udid) {
        if (udid.isEmpty()) return;
        configs_.remove(udid);
        QFile f(configPath());
        if (f.open(QIODevice::WriteOnly)) f.write(QJsonDocument(configs_).toJson());

        bool removedOffline = false;
        for (qsizetype i = devices_.size() - 1; i >= 0; --i) {
            const QVariantMap m = devices_[i].toMap();
            if (m["udid"].toString() == udid && m["connection"].toString() == QStringLiteral("offline")) {
                devices_.removeAt(i);
                removedOffline = true;
            }
        }
        if (removedOffline) emit devicesChanged();

        if (activeUdid_ == udid) {
            if (removedOffline) {
                activeUdid_ = devices_.isEmpty() ? QString() : devices_.first().toMap()["udid"].toString();
            }
            items_.clear();
            filteredItems_.clear();
            selectedItem_.clear();
            applyConfigFor(activeUdid_);
            emit itemsChanged();
            emit selectedItemChanged();
            emit settingsChanged();
            if (!activeUdid_.isEmpty() && !backupDir_.isEmpty()) {
                scan();
            }
        }
        statusLine_ = QStringLiteral("Backup folder removed from list (files on disk untouched)");
        emit statusChanged();
    }

    Q_INVOKABLE void selectItem(int filteredIndex) {
        if (filteredIndex >= 0 && filteredIndex < filteredItems_.size()) {
            selectedItem_ = filteredItems_[filteredIndex].toMap();
        } else {
            selectedItem_.clear();
        }
        emit selectedItemChanged();
    }

    Q_INVOKABLE void scan() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        isDriveDisconnected_ = false;
        emit settingsChanged();
        send({{"type", "scan"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"include_videos", includeVideos_}, {"include_aae", includeAae_}});
        send({{"type", "ai_status"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}});
    }

    Q_INVOKABLE void refreshAiStatus() {
        QJsonObject cmd{{"type", "ai_status"}, {"udid", activeUdid_.isEmpty() ? QStringLiteral("global") : activeUdid_}};
        if (!backupDir_.isEmpty()) cmd["backup_dir"] = backupDir_;
        send(cmd);
    }

    Q_INVOKABLE void toggleAiIndex() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        if (aiIndexing_) {
            aiIndexing_ = false;
            send({{"type", "ai_pause_index"}, {"udid", activeUdid_}});
        } else {
            aiIndexing_ = true;
            send({{"type", "ai_start_index"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}});
        }
        emit aiChanged();
    }

    Q_INVOKABLE void clearAiIndex() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        aiIndexedCount_ = 0;
        aiDbBytes_ = 0;
        aiSearchQuery_.clear();
        aiSearchScores_.clear();
        send({{"type", "ai_clear_index"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}});
        rebuildFiltered();
        emit aiChanged();
    }

    Q_INVOKABLE void acceptAiPrompt() {
        setAiEnabled(true);
    }

    Q_INVOKABLE void dismissAiPrompt() {
        aiPromptDismissed_ = true;
        saveAiDismissed(true);
        emit aiChanged();
    }

    Q_INVOKABLE void deleteAiModels() {
        aiEnabled_ = false;
        aiPromptDismissed_ = true;
        aiReady_ = false;
        aiModelsBytes_ = 0;
        aiDownloading_ = false;
        aiDownloadDetail_.clear();
        aiIndexing_ = false;
        aiSearchQuery_.clear();
        aiSearchScores_.clear();
        saveAiPref(false);
        saveAiDismissed(true);
        QJsonObject cmd{{"type", "ai_delete_models"}, {"udid", activeUdid_.isEmpty() ? QStringLiteral("global") : activeUdid_}};
        if (!backupDir_.isEmpty()) cmd["backup_dir"] = backupDir_;
        send(cmd);
        rebuildFiltered();
        emit aiChanged();
    }

    Q_INVOKABLE void startBackup() {
        lastRunFailedPaths_.clear();
        startBackupSelected(QStringList{});
    }

    Q_INVOKABLE void retryFailed() {
        QStringList failed;
        for (const auto& v : items_) {
            const QVariantMap m = v.toMap();
            if (m["status"].toString() == "failed") failed.append(m["remote_path"].toString());
        }
        if (!failed.isEmpty()) {
            lastRunFailedPaths_.clear();
            startBackupSelected(failed);
        }
    }

    Q_INVOKABLE void freePhoneSpace() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        QJsonArray paths;
        for (const auto& v : items_) {
            const QVariantMap m = v.toMap();
            if (m["status"].toString() == "backed_up" && !m["file_name"].toString().endsWith(".aae", Qt::CaseInsensitive)) {
                paths.append(m["remote_path"].toString());
            }
        }
        if (paths.isEmpty()) return;
        isRunning_ = true;
        isVerifying_ = false;
        progressValue_ = 0.0;
        statusLine_ = "Verifying backups and freeing space on device...";
        emit runningChanged();
        emit progressChanged();
        emit statusChanged();
        send({{"type", "delete_from_device"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"remote_paths", paths}});
    }

    Q_INVOKABLE void migrateLayout() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        isRunning_ = true;
        emit runningChanged();
        send({{"type", "migrate_layout"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"organize_by_month", organizeByMonth_}, {"date_prefix", datePrefix_}});
    }

    Q_INVOKABLE void startBackupSelected(const QStringList& remotePaths) {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        isRunning_ = true;
        isVerifying_ = false;
        isImporting_ = false;
        isCancelling_ = false;
        isPaused_ = false;
        completedBytes_ = 0;
        progressValue_ = 0.0;
        transferTimer_.restart();
        emit runningChanged();
        emit progressChanged();
        QJsonObject cmd{
            {"type", "start_backup"},
            {"udid", activeUdid_},
            {"backup_dir", backupDir_},
            {"include_videos", includeVideos_},
            {"include_aae", includeAae_},
            {"date_prefix", datePrefix_},
            {"organize_by_month", organizeByMonth_}
        };
        if (!remotePaths.isEmpty()) {
            cmd["only_remote_paths"] = QJsonArray::fromStringList(remotePaths);
        }
        send(cmd);
    }

    Q_INVOKABLE void cancel() {
        if (!isRunning_ || isCancelling_) return;
        isCancelling_ = true;
        statusLine_ = "Pausing...";
        emit runningChanged();
        emit statusChanged();
        send({{"type", "cancel"}});
    }

    Q_INVOKABLE void verify() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        isRunning_ = true;
        isVerifying_ = true;
        isImporting_ = false;
        isCancelling_ = false;
        isPaused_ = false;
        progressValue_ = 0.0;
        emit runningChanged();
        emit progressChanged();
        send({{"type", "verify_backup"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"prune_orphan_aae", pruneAae_}});
    }

    Q_INVOKABLE void importFolder(const QUrl& folderUrl, bool deleteSource = false) {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        isRunning_ = true;
        isVerifying_ = false;
        isImporting_ = true;
        isCancelling_ = false;
        isPaused_ = false;
        progressValue_ = 0.01;
        importAlertText_.clear();
        const QString localPath = folderUrl.toLocalFile();
        statusLine_ = QString("Scanning %1...").arg(QFileInfo(localPath).fileName());
        transferTimer_.restart();
        emit runningChanged();
        emit progressChanged();
        emit statusChanged();
        send({{"type", "import_folder"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"source_dir", localPath}, {"include_videos", includeVideos_}, {"include_aae", includeAae_}, {"date_prefix", datePrefix_}, {"organize_by_month", organizeByMonth_}, {"delete_source", deleteSource}});
    }

    Q_INVOKABLE void deleteSelected() {
        const QString rp = selectedItem_["remote_path"].toString();
        const QString dn = selectedItem_["dest_name"].toString();
        if (activeUdid_.isEmpty() || backupDir_.isEmpty() || rp.isEmpty() || dn.isEmpty()) return;
        send({{"type", "delete_from_disk"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"remote_path", rp}, {"dest_name", dn}, {"remove_orphan_aae", pruneAae_}});
    }

    Q_INVOKABLE void revealSelected() {
        const QString dn = selectedItem_["dest_name"].toString();
        if (!backupDir_.isEmpty() && !dn.isEmpty()) {
            QDesktopServices::openUrl(QUrl::fromLocalFile(backupDir_ + "/" + dn));
        } else {
            revealBackupDir();
        }
    }

    Q_INVOKABLE void revealBackupDir() {
        if (!backupDir_.isEmpty()) QDesktopServices::openUrl(QUrl::fromLocalFile(backupDir_));
    }

signals:
    void devicesChanged();
    void itemsChanged();
    void selectedItemChanged();
    void statusChanged();
    void runningChanged();
    void progressChanged();
    void filterChanged();
    void settingsChanged();
    void aiChanged();

private:
    static QString aiPrefPath() {
        QString dir = QStandardPaths::writableLocation(QStandardPaths::AppDataLocation);
        QDir().mkpath(dir);
        return dir + "/ai_enabled";
    }

    static void saveAiPref(bool enabled) {
        QFile f(aiPrefPath());
        if (f.open(QIODevice::WriteOnly)) {
            f.write(enabled ? "1" : "0");
        }
    }

    static QString aiDismissedPath() {
        QString dir = QStandardPaths::writableLocation(QStandardPaths::AppDataLocation);
        QDir().mkpath(dir);
        return dir + "/ai_prompt_dismissed";
    }

    static void saveAiDismissed(bool dismissed) {
        QFile f(aiDismissedPath());
        if (f.open(QIODevice::WriteOnly)) {
            f.write(dismissed ? "1" : "0");
        }
    }

    static QString workerBinary() {
        QString beside = QCoreApplication::applicationDirPath() + "/backup-worker";
        return QFile::exists(beside) ? beside : QStringLiteral("backup-worker");
    }

    static QString configPath() {
        QString dir = QStandardPaths::writableLocation(QStandardPaths::AppDataLocation);
        QDir().mkpath(dir);
        return dir + "/devices.json";
    }

    void loadConfigs() {
        QFile f(configPath());
        if (f.open(QIODevice::ReadOnly)) {
            configs_ = QJsonDocument::fromJson(f.readAll()).object();
        }
        QFile af(aiPrefPath());
        if (af.open(QIODevice::ReadOnly)) {
            aiEnabled_ = (QString::fromUtf8(af.readAll()).trimmed() == "1");
        }
        QFile df(aiDismissedPath());
        if (df.open(QIODevice::ReadOnly)) {
            aiPromptDismissed_ = (QString::fromUtf8(df.readAll()).trimmed() == "1");
        }
    }

    void saveActiveConfig() {
        if (activeUdid_.isEmpty()) return;
        QJsonObject obj;
        obj["backup_dir"] = backupDir_;
        obj["auto_backup"] = autoBackup_;
        obj["include_videos"] = includeVideos_;
        obj["include_aae"] = includeAae_;
        obj["prune_orphan_aae"] = pruneAae_;
        obj["date_prefix"] = datePrefix_;
        obj["organize_by_month"] = organizeByMonth_;
        for (const auto& v : devices_) {
            const QVariantMap m = v.toMap();
            if (m["udid"].toString() == activeUdid_) {
                obj["device_name"] = m["name"].toString();
                obj["device_class"] = m["device_class"].toString();
                obj["platform"] = m["platform"].toString();
                break;
            }
        }
        configs_[activeUdid_] = obj;
        QFile f(configPath());
        if (f.open(QIODevice::WriteOnly)) {
            f.write(QJsonDocument(configs_).toJson());
        }
    }

    void applyConfigFor(const QString& udid) {
        if (configs_.contains(udid)) {
            QJsonObject obj = configs_[udid].toObject();
            backupDir_ = obj["backup_dir"].toString();
            autoBackup_ = obj["auto_backup"].toBool(false);
            includeVideos_ = obj["include_videos"].toBool(true);
            includeAae_ = obj["include_aae"].toBool(false);
            pruneAae_ = obj["prune_orphan_aae"].toBool(true);
            datePrefix_ = obj["date_prefix"].toBool(false);
            organizeByMonth_ = obj["organize_by_month"].toBool(false);
        } else {
            backupDir_.clear();
            autoBackup_ = false;
            includeVideos_ = true;
            includeAae_ = false;
            pruneAae_ = true;
            datePrefix_ = false;
            organizeByMonth_ = false;
        }
    }

    void send(const QJsonObject& obj) {
        if (worker_.state() == QProcess::Running) {
            worker_.write(QJsonDocument(obj).toJson(QJsonDocument::Compact) + "\n");
        }
    }

    void requestMissingThumbnails() {
        if (activeUdid_.isEmpty()) return;
        QJsonArray req;
        for (const auto& v : items_) {
            const QVariantMap m = v.toMap();
            const QString rp = m["remote_path"].toString();
            if (thumbs_.contains(rp) || requestedThumbs_.contains(rp)) continue;
            requestedThumbs_.insert(rp);
            QJsonArray entry;
            entry.append(rp);
            entry.append(m["size"].toDouble());
            entry.append(m["mtime_secs"].toDouble());
            if (m["dest_name"].isNull() || m["dest_name"].toString().isEmpty()) {
                entry.append(QJsonValue::Null);
            } else {
                entry.append(m["dest_name"].toString());
            }
            req.append(entry);
            if (req.size() >= 40) {
                send({{"type", "generate_thumbnails"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"items", req}});
                req = QJsonArray();
            }
        }
        if (!req.isEmpty()) {
            send({{"type", "generate_thumbnails"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"items", req}});
        }
    }

    void rebuildFiltered() {
        filteredItems_.clear();
        const QString qTrim = searchText_.trimmed();
        const QString q = qTrim.toLower();
        const bool useAi = aiEnabled_ && aiReady_ && aiIndexedCount_ > 0
            && qTrim.size() >= 2 && aiSearchQuery_ == qTrim && !aiSearchScores_.isEmpty();
        for (const auto& v : items_) {
            QVariantMap m = v.toMap();
            const QString status = m["status"].toString();
            const QString rp = m["remote_path"].toString();
            const bool isAae = m["file_name"].toString().endsWith(QStringLiteral(".aae"), Qt::CaseInsensitive);
            if (filterMode_ == "aae") {
                if (!isAae) continue;
            } else if (filterMode_ == "failed") {
                if (status != "failed") continue;
            } else {
                if (isAae) continue;
                if (filterMode_ != "all" && status != filterMode_) continue;
            }
            if (!q.isEmpty()) {
                const bool nameHit = m["file_name"].toString().toLower().contains(q);
                const bool aiHit = useAi && aiSearchScores_.contains(rp);
                if (!nameHit && !aiHit) continue;
            }
            m["thumb_path"] = thumbs_.value(rp);
            filteredItems_.append(m);
        }
        if (useAi) {
            std::sort(filteredItems_.begin(), filteredItems_.end(), [this, &q](const QVariant& va, const QVariant& vb) {
                const QVariantMap a = va.toMap();
                const QVariantMap b = vb.toMap();
                const double aScore = (a["file_name"].toString().toLower().contains(q) ? 10.0 : 0.0)
                    + aiSearchScores_.value(a["remote_path"].toString(), 0.0);
                const double bScore = (b["file_name"].toString().toLower().contains(q) ? 10.0 : 0.0)
                    + aiSearchScores_.value(b["remote_path"].toString(), 0.0);
                return aScore > bScore;
            });
        }
        emit itemsChanged();
    }

    void handleEvent(const QJsonObject& ev) {
        const QString type = ev["type"].toString();
        if (type == "scan_complete") {
            isDriveDisconnected_ = false;
            emit settingsChanged();
            items_.clear();
            for (const auto& v : ev["items"].toArray()) {
                QVariantMap m = v.toObject().toVariantMap();
                if (m["status"].toString() == "pending" && lastRunFailedPaths_.contains(m["remote_path"].toString())) {
                    m["status"] = "failed";
                }
                items_.append(m);
            }
            totalPendingBytes_ = ev["total_pending_bytes"].toDouble();
            const double savedBytes = ev["dedup_saved_bytes"].toDouble();
            const int savedCount = ev["dedup_saved_count"].toInt();
            summaryLine_ = savedBytes > 0
                ? QString("Saved %1 MB via BLAKE3 (%2 skipped)").arg(savedBytes / (1024.0 * 1024.0), 0, 'f', 1).arg(savedCount)
                : QString();
            QString freeStr;
            if (!ev["free_space_bytes"].isNull()) {
                double freeGb = ev["free_space_bytes"].toDouble() / (1024.0 * 1024.0 * 1024.0);
                freeStr = QString(" • %1 GB free").arg(freeGb, 0, 'f', 1);
            }
            statusLine_ = QString("%1 items • %2 on phone • %3 on disk only • %4 pending%5")
                .arg(ev["total_files"].toInt())
                .arg(ev["backed_up_files"].toInt())
                .arg(ev["archived_files"].toInt())
                .arg(ev["pending_files"].toInt())
                .arg(freeStr);
            rebuildFiltered();
            requestMissingThumbnails();
            emit statusChanged();
        } else if (type == "thumbnail_ready") {
            thumbs_.insert(ev["remote_path"].toString(), ev["thumb_path"].toString());
            rebuildFiltered();
        } else if (type == "stage_progress") {
            if (isCancelling_) return;
            const QString detail = ev["detail"].toString();
            if (ev.contains("progress") && ev["progress"].isDouble()) {
                progressValue_ = qMax(progressValue_, qMin(1.0, ev["progress"].toDouble()));
            }
            if (!detail.isEmpty()) statusLine_ = detail;
            emit progressChanged();
            emit statusChanged();
        } else if (type == "file_progress") {
            if (isCancelling_) return;
            const double written = ev["bytes_written"].toDouble();
            const double total = ev["total_bytes"].toDouble();
            const QString dn = ev["dest_name"].toString();
            const QString rp = ev["remote_path"].toString();
            if (isVerifying_ && total > 0) {
                progressValue_ = qMin(1.0, written / total);
                statusLine_ = QString("Verifying %1...").arg(dn);
            } else if (isImporting_ && total > 0) {
                progressValue_ = qMax(progressValue_, qMin(1.0, written / total));
                const QString verb = rp.startsWith(QStringLiteral("imported-zip://"))
                    ? QStringLiteral("Unzipping")
                    : QStringLiteral("Importing");
                statusLine_ = QString("%1 %2...").arg(verb, dn);
            } else {
                const double done = completedBytes_ + written;
                if (totalPendingBytes_ > 0) {
                    progressValue_ = qMin(1.0, done / totalPendingBytes_);
                }
                QString speedStr;
                const double secs = transferTimer_.isValid() ? (transferTimer_.elapsed() / 1000.0) : 0.0;
                if (secs > 0.25 && done > 0.0) {
                    const double bps = done / secs;
                    const double mbps = bps / (1024.0 * 1024.0);
                    if (totalPendingBytes_ > done && bps > 0.0) {
                        const qint64 rem = static_cast<qint64>((totalPendingBytes_ - done) / bps);
                        speedStr = QString(" • %1 MB/s • ~%2s left").arg(mbps, 0, 'f', 1).arg(rem);
                    } else {
                        speedStr = QString(" • %1 MB/s").arg(mbps, 0, 'f', 1);
                    }
                }
                statusLine_ = QString("Backing up %1%2").arg(dn, speedStr);
            }
            emit progressChanged();
            emit statusChanged();
        } else if (type == "file_completed") {
            const QString rp = ev["remote_path"].toString();
            const QString dn = ev["dest_name"].toString();
            lastRunFailedPaths_.remove(rp);
            for (auto& v : items_) {
                QVariantMap m = v.toMap();
                if (m["remote_path"].toString() == rp) {
                    completedBytes_ += m["size"].toDouble();
                    m["status"] = "backed_up";
                    m["dest_name"] = dn;
                    v = m;
                    break;
                }
            }
            rebuildFiltered();
        } else if (type == "file_failed") {
            const QString rp = ev["remote_path"].toString();
            lastRunFailedPaths_.insert(rp);
            for (auto& v : items_) {
                QVariantMap m = v.toMap();
                if (m["remote_path"].toString() == rp) {
                    m["status"] = "failed";
                    v = m;
                    break;
                }
            }
            rebuildFiltered();
        } else if (type == "deleted_from_device") {
            isRunning_ = false;
            statusLine_ = QString("Freed %1 MB (%2 removed, %3 skipped)")
                .arg(ev["freed_bytes"].toDouble() / (1024.0 * 1024.0), 0, 'f', 1)
                .arg(ev["deleted_count"].toInt())
                .arg(ev["failed_count"].toInt());
            emit runningChanged();
            emit statusChanged();
            scan();
        } else if (type == "layout_migrated") {
            isRunning_ = false;
            statusLine_ = QString("Migrated %1 files safely").arg(ev["moved_count"].toInt());
            emit runningChanged();
            emit statusChanged();
            scan();
        } else if (type == "backup_complete" || type == "verify_complete" || type == "import_complete") {
            const bool cancelled = ev["cancelled"].toBool(false);
            isRunning_ = false;
            isVerifying_ = false;
            isImporting_ = false;
            isCancelling_ = false;
            isPaused_ = cancelled && type == "backup_complete";
            if (cancelled) {
                if (type == "import_complete") {
                    const int imp = ev["imported_count"].toInt(0);
                    const int del = ev["deleted_source_count"].toInt(0);
                    statusLine_ = del > 0
                        ? QString("Import paused (%1 imported, %2 deleted from source)").arg(imp).arg(del)
                        : QString("Import paused (%1 imported)").arg(imp);
                } else {
                    statusLine_ = QString("Paused");
                }
            } else {
                progressValue_ = 1.0;
                if (type == "import_complete") {
                    const int imp = ev["imported_count"].toInt(0);
                    const int dup = ev["deduped_count"].toInt(0);
                    const int fail = ev["failed_count"].toInt(0);
                    const int del = ev["deleted_source_count"].toInt(0);
                    statusLine_ = QString("Imported %1 files (%2 duplicates skipped, %3 failed, %4 deleted from source)")
                        .arg(imp).arg(dup).arg(fail).arg(del);
                    const QJsonArray errArr = ev["errors"].toArray();
                    if (fail > 0 || !errArr.isEmpty()) {
                        QStringList lines;
                        for (int i = 0; i < errArr.size() && i < 6; ++i) {
                            lines.append(errArr[i].toString());
                        }
                        if (errArr.size() > 6) lines.append(QString("...and %1 more.").arg(errArr.size() - 6));
                        importAlertText_ = lines.isEmpty()
                            ? QString("%1 file(s) failed during import.").arg(fail)
                            : lines.join("\n");
                    }
                } else {
                    statusLine_ = QString("Finished: %1").arg(type);
                }
            }
            emit runningChanged();
            emit progressChanged();
            emit statusChanged();
            scan();
        } else if (type == "deleted_from_disk") {
            const QString rp = ev["remote_path"].toString();
            for (qsizetype i = items_.size() - 1; i >= 0; --i) {
                if (items_[i].toMap()["remote_path"].toString() == rp) items_.removeAt(i);
            }
            selectedItem_.clear();
            emit selectedItemChanged();
            rebuildFiltered();
            scan();
        } else if (type == "ai_status") {
            aiReady_ = ev["ready"].toBool(false);
            aiModelsBytes_ = ev["models_bytes"].toDouble(0.0);
            aiIndexedCount_ = ev["indexed_count"].toInt(0);
            aiTotalCount_ = ev["total_count"].toInt(0);
            aiDbBytes_ = ev["ai_db_bytes"].toDouble(0.0);
            aiIndexing_ = ev["indexing"].toBool(false);
            aiDownloading_ = false;
            emit aiChanged();
        } else if (type == "ai_download_progress") {
            const double dl = ev["downloaded_bytes"].toDouble(0.0) / (1024.0 * 1024.0);
            const double tot = ev["total_bytes"].toDouble(0.0) / (1024.0 * 1024.0);
            const QString file = ev["file"].toString();
            aiDownloading_ = true;
            aiDownloadDetail_ = QString("Downloading %1: %2 / %3 MB").arg(file).arg(dl, 0, 'f', 1).arg(tot, 0, 'f', 1);
            emit aiChanged();
        } else if (type == "ai_download_complete") {
            aiDownloading_ = false;
            aiDownloadDetail_.clear();
            aiReady_ = ev["ready"].toBool(false);
            aiModelsBytes_ = ev["models_bytes"].toDouble(0.0);
            emit aiChanged();
        } else if (type == "ai_index_progress") {
            aiIndexing_ = true;
            aiIndexedCount_ = ev["indexed"].toInt(0);
            aiTotalCount_ = ev["total"].toInt(0);
            emit aiChanged();
        } else if (type == "ai_index_complete") {
            aiIndexing_ = false;
            aiIndexedCount_ = ev["indexed"].toInt(0);
            aiTotalCount_ = ev["total"].toInt(0);
            aiDbBytes_ = ev["ai_db_bytes"].toDouble(0.0);
            emit aiChanged();
        } else if (type == "ai_search_results") {
            aiSearchScores_.clear();
            aiSearchQuery_ = ev["query"].toString();
            for (const auto& v : ev["matches"].toArray()) {
                const QJsonObject m = v.toObject();
                const QString rp = m["remote_path"].toString();
                if (!rp.isEmpty()) aiSearchScores_[rp] = m["score"].toDouble(0.0);
            }
            rebuildFiltered();
        } else if (type == "drive_disconnected") {
            isRunning_ = false;
            isVerifying_ = false;
            isImporting_ = false;
            isCancelling_ = false;
            aiIndexing_ = false;
            isDriveDisconnected_ = true;
            const QString bpath = ev["backup_dir"].toString(backupDir_);
            statusLine_ = QString("External drive disconnected (%1)").arg(QDir(bpath).dirName());
            emit runningChanged();
            emit aiChanged();
            emit settingsChanged();
            emit statusChanged();
        } else if (type == "error") {
            aiDownloading_ = false;
            aiIndexing_ = false;
            emit aiChanged();
            const QString msg = ev["message"].toString();
            if (isImporting_) {
                statusLine_ = QString("Warning: %1").arg(msg);
                emit statusChanged();
            } else {
                isRunning_ = false;
                isVerifying_ = false;
                statusLine_ = msg;
                emit runningChanged();
                emit statusChanged();
            }
        }
    }

    QProcess worker_;
    QProcess* devicePollProc_{nullptr};
    QTimer pollTimer_;
    QJsonObject configs_;
    QVariantList devices_;
    QVariantList items_;
    QVariantList filteredItems_;
    QVariantMap selectedItem_;
    QHash<QString, QString> thumbs_;
    QSet<QString> requestedThumbs_;
    QString activeUdid_;
    QString backupDir_;
    QString statusLine_{"Ready"};
    QString summaryLine_;
    QString importAlertText_;
    QString filterMode_{"all"};
    QString searchText_;
    QSet<QString> lastRunFailedPaths_;
    bool isRunning_{false};
    bool isVerifying_{false};
    bool isImporting_{false};
    bool isCancelling_{false};
    bool isPaused_{false};
    bool isDriveDisconnected_{false};
    double progressValue_{0.0};
    double completedBytes_{0.0};
    double totalPendingBytes_{0.0};
    QElapsedTimer transferTimer_;
    bool autoBackup_{false};
    bool includeVideos_{true};
    bool includeAae_{false};
    bool pruneAae_{true};
    bool datePrefix_{false};
    bool organizeByMonth_{false};
    bool allowWifi_{false};
    QTimer aiSearchTimer_;
    bool aiEnabled_{false};
    bool aiPromptDismissed_{false};
    bool aiReady_{false};
    double aiModelsBytes_{0.0};
    bool aiDownloading_{false};
    QString aiDownloadDetail_;
    int aiIndexedCount_{0};
    int aiTotalCount_{0};
    double aiDbBytes_{0.0};
    bool aiIndexing_{false};
    QString aiSearchQuery_;
    QHash<QString, double> aiSearchScores_;
};

int main(int argc, char** argv) {
    QGuiApplication app(argc, argv);
    app.setOrganizationName("UniversalPhotoBackup");
    app.setApplicationName("UniversalPhotoBackup");
    QQuickStyle::setStyle("org.kde.desktop");

    WorkerBridge bridge;
    QQmlApplicationEngine engine;
    engine.rootContext()->setContextProperty("bridge", &bridge);
    engine.load(QUrl(QStringLiteral("qrc:/Main.qml")));
    if (engine.rootObjects().isEmpty()) return 1;
    return app.exec();
}

#include "main.moc"
