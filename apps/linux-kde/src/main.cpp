#include <QClipboard>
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
    Q_PROPERTY(QString appVersion READ appVersion CONSTANT)
    Q_PROPERTY(bool updateChecking READ updateChecking NOTIFY updateChanged)
    Q_PROPERTY(bool updateAvailable READ updateAvailable NOTIFY updateChanged)
    Q_PROPERTY(QString updateLatestVersion READ updateLatestVersion NOTIFY updateChanged)
    Q_PROPERTY(QString updateReleaseNotes READ updateReleaseNotes NOTIFY updateChanged)
    Q_PROPERTY(bool updateCanInstall READ updateCanInstall NOTIFY updateChanged)
    Q_PROPERTY(bool updateDownloading READ updateDownloading NOTIFY updateChanged)
    Q_PROPERTY(double updateProgress READ updateProgress NOTIFY updateChanged)
    Q_PROPERTY(QString updateStatusText READ updateStatusText NOTIFY updateChanged)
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
    Q_PROPERTY(QString sortMode READ sortMode WRITE setSortMode NOTIFY filterChanged)
    Q_PROPERTY(QStringList availableYears READ availableYears NOTIFY itemsChanged)
    Q_PROPERTY(QVariantList places READ places NOTIFY placesChanged)
    Q_PROPERTY(QString selectedPlace READ selectedPlace WRITE setSelectedPlace NOTIFY placesChanged)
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
    Q_PROPERTY(bool aiFacesEnabled READ aiFacesEnabled WRITE setAiFacesEnabled NOTIFY aiChanged)
    Q_PROPERTY(bool aiVideosEnabled READ aiVideosEnabled WRITE setAiVideosEnabled NOTIFY aiChanged)
    Q_PROPERTY(QString aiPackId READ aiPackId NOTIFY aiChanged)
    Q_PROPERTY(QString pendingPackSwitch READ pendingPackSwitch NOTIFY aiChanged)
    Q_PROPERTY(QString unusedPackLabel READ unusedPackLabel NOTIFY aiChanged)
    Q_PROPERTY(bool aiReady READ aiReady NOTIFY aiChanged)
    Q_PROPERTY(bool showAiPrompt READ showAiPrompt NOTIFY aiChanged)
    Q_PROPERTY(bool aiDownloading READ aiDownloading NOTIFY aiChanged)
    Q_PROPERTY(double aiDownloadFraction READ aiDownloadFraction NOTIFY aiChanged)
    Q_PROPERTY(QString aiDownloadDetail READ aiDownloadDetail NOTIFY aiChanged)
    Q_PROPERTY(bool aiIndexing READ aiIndexing NOTIFY aiChanged)
    Q_PROPERTY(double aiIndexFraction READ aiIndexFraction NOTIFY aiChanged)
    Q_PROPERTY(QString aiIndexProgressText READ aiIndexProgressText NOTIFY aiChanged)
    Q_PROPERTY(int aiUnindexedCount READ aiUnindexedCount NOTIFY aiChanged)
    Q_PROPERTY(bool showAiUnindexedBar READ showAiUnindexedBar NOTIFY aiChanged)
    Q_PROPERTY(QString aiNoticeMessage READ aiNoticeMessage NOTIFY aiChanged)
    Q_PROPERTY(bool statusIsError READ statusIsError NOTIFY statusChanged)
    Q_PROPERTY(bool aiHasIndex READ aiHasIndex NOTIFY aiChanged)
    Q_PROPERTY(bool aiHasModels READ aiHasModels NOTIFY aiChanged)
    Q_PROPERTY(int aiIndexedCount READ aiIndexedCount NOTIFY aiChanged)
    Q_PROPERTY(QString aiModelsText READ aiModelsText NOTIFY aiChanged)
    Q_PROPERTY(QString aiFolderText READ aiFolderText NOTIFY aiChanged)
    Q_PROPERTY(QVariantList aiPeople READ aiPeople NOTIFY aiChanged)
    Q_PROPERTY(QVariantList peopleCards READ peopleCards NOTIFY aiChanged)
    Q_PROPERTY(QStringList aiPeopleOptions READ aiPeopleOptions NOTIFY aiChanged)
    Q_PROPERTY(QString activeSection READ activeSection WRITE setActiveSection NOTIFY aiChanged)
    Q_PROPERTY(QString peopleSearch READ peopleSearch WRITE setPeopleSearch NOTIFY aiChanged)
    Q_PROPERTY(bool peopleShowSingle READ peopleShowSingle WRITE setPeopleShowSingle NOTIFY aiChanged)
    Q_PROPERTY(int selectedPersonClusterId READ selectedPersonClusterId NOTIFY aiChanged)
    Q_PROPERTY(QString selectedPersonAvatar READ selectedPersonAvatar NOTIFY aiChanged)
    Q_PROPERTY(int selectedPersonIndex READ selectedPersonIndex NOTIFY aiChanged)
    Q_PROPERTY(bool hasSearchOrPerson READ hasSearchOrPerson NOTIFY filterChanged)
    Q_PROPERTY(QString emptySearchTitle READ emptySearchTitle NOTIFY aiChanged)
    Q_PROPERTY(QString emptySearchSubtitle READ emptySearchSubtitle NOTIFY aiChanged)
    Q_PROPERTY(bool emptySearchCanIndex READ emptySearchCanIndex NOTIFY aiChanged)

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
            if (aiEnabled_ && aiReady_ && (aiIndexedCount_ > 0 || aiVideoIndexedCount_ > 0) && q.size() >= 2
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

    QString appVersion() const {
#ifdef APP_VERSION
        return QStringLiteral(APP_VERSION);
#else
        return QStringLiteral("0.4.0");
#endif
    }
    bool updateChecking() const { return updateChecking_; }
    bool updateAvailable() const { return updateAvailable_; }
    QString updateLatestVersion() const { return updateLatestVersion_; }
    QString updateReleaseNotes() const { return updateReleaseNotes_; }
    bool updateCanInstall() const { return updateAvailable_ && !updateAssetUrl_.isEmpty() && !updateDownloading_; }
    bool updateDownloading() const { return updateDownloading_; }
    double updateProgress() const { return updateProgress_; }
    QString updateStatusText() const { return updateStatusText_; }

    Q_INVOKABLE void checkForUpdates() {
        updateChecking_ = true;
        updateStatusText_ = QStringLiteral("Checking GitHub Releases...");
        emit updateChanged();
        send({
            {"type", "check_update"},
            {"current_version", appVersion()},
            {"flavor", "kde"},
            {"current_exe", QCoreApplication::applicationFilePath()}
        });
    }

    Q_INVOKABLE void installUpdate() {
        if (updateAssetUrl_.isEmpty() || updateAssetName_.isEmpty()) return;
        updateDownloading_ = true;
        updateProgress_ = 0.0;
        updateStatusText_ = QStringLiteral("Starting update download...");
        emit updateChanged();
        send({
            {"type", "install_update"},
            {"asset_url", updateAssetUrl_},
            {"asset_name", updateAssetName_},
            {"package_type", updatePackageType_},
            {"current_exe", QCoreApplication::applicationFilePath()}
        });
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
    bool aiFacesEnabled() const { return aiFacesEnabled_; }
    bool aiVideosEnabled() const { return aiVideosEnabled_; }
    QString aiPackId() const { return aiPackId_; }
    QString pendingPackSwitch() const { return pendingPackSwitch_; }
    QString unusedPackLabel() const {
        const bool otherIsAccurate = (aiPackId_ != "accurate");
        const double bytes = otherIsAccurate ? aiAccurateBytes_ : aiLightBytes_;
        if (bytes <= 0.0) return QString();
        const QString name = otherIsAccurate ? QStringLiteral("Accurate") : QStringLiteral("Light / Fast");
        return QString("Remove Unused %1 Pack (%2 MB)").arg(name).arg(bytes / (1024.0 * 1024.0), 0, 'f', 1);
    }
    bool aiReady() const { return aiReady_; }
    bool showAiPrompt() const {
        return !aiEnabled_ && !aiPromptDismissed_ && !aiDownloading_
            && (aiIndexedCount_ > 0 || aiDbBytes_ > 0);
    }
    bool aiDownloading() const { return aiDownloading_; }
    double aiDownloadFraction() const { return aiDownloadFraction_; }
    QString aiDownloadDetail() const {
        return aiDownloadDetail_.isEmpty() ? QStringLiteral("Downloading AI models...") : aiDownloadDetail_;
    }
    bool aiIndexing() const { return aiIndexing_; }
    double aiIndexFraction() const {
        return aiIndexTotal_ > 0 ? qBound(0.0, double(aiIndexDone_) / double(aiIndexTotal_), 1.0) : 0.0;
    }
    QString aiIndexProgressText() const {
        return QString("AI Indexing %1 / %2 items...").arg(aiIndexDone_).arg(aiIndexTotal_);
    }
    int aiUnindexedCount() const {
        const int photos = qMax(0, aiTotalCount_ - aiIndexedCount_);
        const int videos = aiVideosEnabled_ ? qMax(0, aiVideoTotalCount_ - aiVideoIndexedCount_) : 0;
        return photos + videos;
    }
    bool showAiUnindexedBar() const {
        return !activeUdid_.isEmpty() && !backupDir_.isEmpty()
            && aiEnabled_ && aiReady_ && !aiDownloading_ && !aiIndexing_
            && aiNoticeMessage_.isEmpty() && !aiUnindexedDismissed_ && aiUnindexedCount() > 0;
    }
    QString aiNoticeMessage() const { return aiNoticeMessage_; }
    bool statusIsError() const {
        return statusLine_.startsWith("Error:") || statusLine_.startsWith("AI error:")
            || statusLine_.startsWith("AI indexing skipped") || statusLine_.startsWith("Warning:")
            || statusLine_.contains("failed");
    }
    Q_INVOKABLE void copyToClipboard(const QString& text) {
        if (!text.isEmpty()) QGuiApplication::clipboard()->setText(text);
    }
    bool aiHasIndex() const { return aiDbBytes_ > 0 || aiIndexedCount_ > 0 || aiVideoIndexedCount_ > 0; }
    bool aiHasModels() const { return aiReady_ || aiModelsBytes_ > 0; }
    int aiIndexedCount() const { return aiIndexedCount_; }
    QVariantList aiPeople() const { return aiPeople_; }
    static QString personDisplayName(const QVariantMap& m) {
        const QString n = m["name"].toString().trimmed();
        return n.isEmpty() ? QString("Person #%1").arg(m["cluster_id"].toLongLong()) : n;
    }

    QString activeSection() const { return activeSection_; }
    void setActiveSection(const QString& s) {
        if (activeSection_ == s) return;
        activeSection_ = s;
        emit aiChanged();
        emit filterChanged();
        rebuildFiltered();
        if (s == "people" && selectedPersonClusterId_ < 0) requestPeopleAvatars();
    }
    QString peopleSearch() const { return peopleSearch_; }
    void setPeopleSearch(const QString& q) {
        if (peopleSearch_ == q) return;
        peopleSearch_ = q;
        emit aiChanged();
        requestPeopleAvatars();
    }
    bool peopleShowSingle() const { return peopleShowSingle_; }
    void setPeopleShowSingle(bool v) {
        if (peopleShowSingle_ == v) return;
        peopleShowSingle_ = v;
        emit aiChanged();
        requestPeopleAvatars();
    }
    QString selectedPersonAvatar() const {
        return selectedPersonClusterId_ >= 0 ? faceAvatars_.value(selectedPersonClusterId_) : QString();
    }
    QVariantList peopleCards() const {
        QVariantList out;
        const QString q = peopleSearch_.trimmed().toLower();
        for (const auto& v : aiPeople_) {
            QVariantMap m = v.toMap();
            const qint64 cid = m["cluster_id"].toLongLong();
            const int cnt = m["photo_count"].toInt();
            const QString name = m["name"].toString().trimmed();
            if (!peopleShowSingle_ && cnt < 2 && name.isEmpty()) continue;
            const QString disp = personDisplayName(m);
            if (!q.isEmpty() && !disp.toLower().contains(q)) continue;
            m["display_name"] = disp;
            m["avatar_path"] = faceAvatars_.value(cid);
            out.append(m);
        }
        return out;
    }

    void requestPeopleAvatars() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        QJsonArray req;
        const QVariantList cards = peopleCards();
        for (const auto& v : cards) {
            const QVariantMap m = v.toMap();
            const qint64 cid = m["cluster_id"].toLongLong();
            const QString dn = m["cover_dest_name"].toString();
            if (dn.isEmpty() || faceAvatars_.contains(cid) || requestedAvatars_.contains(cid)) continue;
            requestedAvatars_.insert(cid);
            QJsonArray entry;
            entry.append(cid);
            entry.append(dn);
            entry.append(m["cover_x"].toDouble());
            entry.append(m["cover_y"].toDouble());
            entry.append(m["cover_w"].toDouble());
            entry.append(m["cover_h"].toDouble());
            req.append(entry);
            if (req.size() >= 120) break;
        }
        if (!req.isEmpty()) {
            send({{"type", "ai_generate_face_thumbs"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"items", req}});
        }
    }

    QStringList aiPeopleOptions() const {
        QStringList out{QStringLiteral("All People")};
        const int cap = qMin(int(aiPeople_.size()), 200);
        for (int i = 0; i < cap; ++i) {
            const QVariantMap m = aiPeople_[i].toMap();
            out.append(QString("%1 (%2)").arg(personDisplayName(m)).arg(m["photo_count"].toInt()));
        }
        return out;
    }
    int selectedPersonClusterId() const { return int(selectedPersonClusterId_); }
    int selectedPersonIndex() const {
        if (selectedPersonClusterId_ < 0) return 0;
        for (int i = 0; i < aiPeople_.size(); ++i) {
            if (aiPeople_[i].toMap()["cluster_id"].toLongLong() == selectedPersonClusterId_) return i + 1;
        }
        return 0;
    }
    bool hasSearchOrPerson() const {
        return !searchText_.trimmed().isEmpty() || selectedPersonClusterId_ >= 0;
    }
    QString emptySearchTitle() const {
        if (!aiEnabled_) return QStringLiteral("No Filename Matches");
        if (!aiReady_) return QStringLiteral("Downloading AI Models...");
        if (aiIndexedCount_ == 0 && aiVideoIndexedCount_ == 0) return QStringLiteral("No AI Index Yet");
        return QStringLiteral("No Matches");
    }
    QString emptySearchSubtitle() const {
        if (!aiEnabled_) return QStringLiteral("AI Search is Off. Turn on On-Device AI Search in Settings to search photos and videos by scene or object.");
        if (!aiReady_) return QStringLiteral("On-Device AI models are still downloading. Filename search remains active.");
        if (aiIndexedCount_ == 0 && aiVideoIndexedCount_ == 0) return QStringLiteral("Photos and videos in this folder have not been indexed yet. Backed-up items only.");
        return QStringLiteral("Try different keywords or clear filters. AI search applies to backed-up files only.");
    }
    bool emptySearchCanIndex() const {
        return aiEnabled_ && aiReady_ && aiIndexedCount_ == 0 && aiVideoIndexedCount_ == 0 && !aiIndexing_;
    }
    QString aiModelsText() const {
        if (aiDownloading_) return aiDownloadDetail_.isEmpty() ? QStringLiteral("Downloading...") : aiDownloadDetail_;
        if (aiReady_) return QString("Models ready (%1 MB)").arg(aiModelsBytes_ / (1024.0 * 1024.0), 0, 'f', 1);
        return QStringLiteral("Models not downloaded (~165 MB when enabled)");
    }
    QString aiFolderText() const {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return QStringLiteral("Select or add a locked backup folder first");
        const QString dbStr = aiDbBytes_ > 0
            ? QString(" (%1 MB index)").arg(aiDbBytes_ / (1024.0 * 1024.0), 0, 'f', 1)
            : QString();
        return QString("%1 / %2 photos • %3 / %4 videos • %5 people%6")
            .arg(aiIndexedCount_)
            .arg(aiTotalCount_)
            .arg(aiVideoIndexedCount_)
            .arg(aiVideoTotalCount_)
            .arg(aiPeopleCount_)
            .arg(dbStr);
    }

    void setFilterMode(const QString& m) { filterMode_ = m; emit filterChanged(); rebuildFiltered(); }
    QString sortMode() const { return sortMode_; }
    void setSortMode(const QString& m) { sortMode_ = m; emit filterChanged(); rebuildFiltered(); }
    QStringList availableYears() const {
        QSet<int> yrs;
        for (const auto& v : filteredItems_) {
            const qint64 mt = v.toMap()["mtime_secs"].toLongLong();
            if (mt <= 0) continue;
            const int y = QDateTime::fromSecsSinceEpoch(mt, QTimeZone::utc()).date().year();
            if (y >= 1970 && y <= 2100) yrs.insert(y);
        }
        QList<int> sorted = yrs.values();
        std::sort(sorted.begin(), sorted.end(), std::greater<int>());
        QStringList out;
        for (int y : sorted) out.append(QString::number(y));
        return out;
    }
    Q_INVOKABLE int firstIndexForYear(const QString& yearStr) const {
        bool ok = false;
        const int target = yearStr.toInt(&ok);
        if (!ok) return -1;
        for (int i = 0; i < filteredItems_.size(); ++i) {
            const qint64 mt = filteredItems_[i].toMap()["mtime_secs"].toLongLong();
            if (mt <= 0) continue;
            if (QDateTime::fromSecsSinceEpoch(mt, QTimeZone::utc()).date().year() == target) return i;
        }
        return -1;
    }
    QVariantList places() const { return places_; }
    QString selectedPlace() const { return selectedPlace_; }
    void setSelectedPlace(const QString& p) { selectedPlace_ = p; emit placesChanged(); rebuildFiltered(); }
    void setSearchText(const QString& q) {
        searchText_ = q;
        emit filterChanged();
        const QString trimmed = q.trimmed();
        if (!aiEnabled_ || !aiReady_ || (aiIndexedCount_ == 0 && aiVideoIndexedCount_ == 0) || trimmed.size() < 2) {
            aiSearchTimer_.stop();
            aiSearchQuery_.clear();
            aiSearchScores_.clear();
            aiSearchTimestamps_.clear();
        } else {
            aiSearchTimer_.start();
        }
        rebuildFiltered();
    }

    void setAiEnabled(bool v) {
        aiEnabled_ = v;
        saveBoolPref("ai_enabled", v);
        if (v) {
            aiPromptDismissed_ = false;
            saveBoolPref("ai_prompt_dismissed", false);
            const bool packReady = (aiPackId_ == "accurate") ? aiAccurateReady_ : aiLightReady_;
            if (!packReady) {
                aiDownloading_ = true;
                aiDownloadFraction_ = 0.0;
                aiDownloadDetail_ = QStringLiteral("Starting download...");
                QJsonObject cmd{{"type", "ai_download_models"}, {"udid", activeUdid_.isEmpty() ? QStringLiteral("global") : activeUdid_}, {"pack_id", aiPackId_}};
                if (!backupDir_.isEmpty()) cmd["backup_dir"] = backupDir_;
                send(cmd);
            }
        } else {
            aiSearchTimer_.stop();
            aiIndexing_ = false;
            aiSearchQuery_.clear();
            aiSearchScores_.clear();
            aiSearchTimestamps_.clear();
            send({{"type", "ai_pause_index"}, {"udid", activeUdid_.isEmpty() ? QStringLiteral("global") : activeUdid_}});
            rebuildFiltered();
        }
        emit aiChanged();
    }
    void setAiFacesEnabled(bool v) {
        aiFacesEnabled_ = v;
        saveBoolPref("ai_faces_enabled", v);
        emit aiChanged();
    }
    void setAiVideosEnabled(bool v) {
        aiVideosEnabled_ = v;
        saveBoolPref("ai_videos_enabled", v);
        emit aiChanged();
    }

    Q_INVOKABLE void requestPackSwitch(const QString& newPack) {
        if (newPack == aiPackId_) return;
        if ((aiIndexedCount_ > 0 || aiDbBytes_ > 0) && !aiDbPackId_.isEmpty() && aiDbPackId_ != newPack) {
            pendingPackSwitch_ = newPack;
            emit aiChanged();
            return;
        }
        applyPackSwitch(newPack, false);
    }

    Q_INVOKABLE void confirmPackSwitch() {
        if (pendingPackSwitch_.isEmpty()) return;
        const QString target = pendingPackSwitch_;
        pendingPackSwitch_.clear();
        applyPackSwitch(target, true);
    }

    Q_INVOKABLE void cancelPackSwitch() {
        pendingPackSwitch_.clear();
        emit aiChanged();
    }

    Q_INVOKABLE void removeUnusedPack() {
        const QString other = (aiPackId_ == "accurate") ? QStringLiteral("light") : QStringLiteral("accurate");
        QJsonObject cmd{{"type", "ai_delete_models"}, {"udid", activeUdid_.isEmpty() ? QStringLiteral("global") : activeUdid_}, {"pack_id", other}};
        if (!backupDir_.isEmpty()) cmd["backup_dir"] = backupDir_;
        send(cmd);
    }

    void applyPackSwitch(const QString& newPack, bool clearIndex) {
        aiPackId_ = newPack;
        saveStringPref("ai_pack_id", newPack);
        if (clearIndex && !activeUdid_.isEmpty() && !backupDir_.isEmpty()) {
            send({{"type", "ai_clear_index"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}});
        }
        const bool packReady = (newPack == "ultra") ? aiUltraReady_ : ((newPack == "accurate") ? aiAccurateReady_ : aiLightReady_);
        aiReady_ = packReady;
        if (aiEnabled_ && !packReady) {
            aiDownloading_ = true;
            aiDownloadFraction_ = 0.0;
            aiDownloadDetail_ = QStringLiteral("Starting download...");
            QJsonObject cmd{{"type", "ai_download_models"}, {"udid", activeUdid_.isEmpty() ? QStringLiteral("global") : activeUdid_}, {"pack_id", newPack}};
            if (!backupDir_.isEmpty()) cmd["backup_dir"] = backupDir_;
            send(cmd);
        } else {
            QJsonObject cmd{{"type", "ai_status"}, {"udid", activeUdid_.isEmpty() ? QStringLiteral("global") : activeUdid_}, {"pack_id", newPack}};
            if (!backupDir_.isEmpty()) cmd["backup_dir"] = backupDir_;
            send(cmd);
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
        aiPeople_.clear();
        activeSection_ = QStringLiteral("photos");
        selectedPersonClusterId_ = -1;
        loadingPersonClusterId_ = -1;
        places_.clear();
        selectedPlace_.clear();
        didRescanForPlaces_ = false;
        personFilterPaths_.clear();
        personPathsCache_.clear();
        faceAvatars_.clear();
        requestedAvatars_.clear();
        aiUnindexedDismissed_ = false;
        aiSearchQuery_.clear();
        aiSearchScores_.clear();
        aiSearchTimestamps_.clear();
        aiIndexedCount_ = 0;
        aiTotalCount_ = 0;
        aiVideoIndexedCount_ = 0;
        aiVideoTotalCount_ = 0;
        aiPeopleCount_ = 0;
        aiDbBytes_ = 0;
        aiIndexing_ = false;
        aiNoticeMessage_.clear();
        applyConfigFor(udid);
        emit itemsChanged();
        emit selectedItemChanged();
        emit settingsChanged();
        emit filterChanged();
        emit aiChanged();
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
        send({{"type", "ai_list_people"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}});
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
            aiUnindexedDismissed_ = false;
            aiNoticeMessage_.clear();
            aiIndexing_ = true;
            send({{"type", "ai_start_index"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"index_faces", aiFacesEnabled_}, {"index_videos", aiVideosEnabled_}, {"pack_id", aiPackId_}});
        }
        emit aiChanged();
    }

    Q_INVOKABLE void startAiIndexNow() {
        if (!aiIndexing_) toggleAiIndex();
    }

    Q_INVOKABLE void dismissAiUnindexedBar() {
        aiUnindexedDismissed_ = true;
        emit aiChanged();
    }

    Q_INVOKABLE void dismissAiNotice() {
        aiNoticeMessage_.clear();
        emit aiChanged();
    }

    Q_INVOKABLE void selectPersonById(qint64 cid) {
        activeSection_ = QStringLiteral("people");
        if (cid < 0) {
            backToPeople();
            return;
        }
        if (personPathsCache_.contains(cid)) {
            loadingPersonClusterId_ = -1;
            selectedPersonClusterId_ = cid;
            personFilterPaths_ = personPathsCache_.value(cid);
            emit filterChanged();
            emit aiChanged();
            rebuildFiltered();
            return;
        }
        loadingPersonClusterId_ = cid;
        if (!activeUdid_.isEmpty() && !backupDir_.isEmpty()) {
            send({{"type", "ai_person_photos"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"cluster_id", cid}});
        }
        emit aiChanged();
    }

    Q_INVOKABLE void backToPeople() {
        loadingPersonClusterId_ = -1;
        selectedPersonClusterId_ = -1;
        personFilterPaths_.clear();
        emit filterChanged();
        emit aiChanged();
        rebuildFiltered();
        requestPeopleAvatars();
    }

    Q_INVOKABLE void renamePersonById(qint64 cid, const QString& newName) {
        const QString trimmed = newName.trimmed();
        if (cid < 0 || trimmed.isEmpty() || activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        send({{"type", "ai_rename_person"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"cluster_id", cid}, {"name", trimmed}});
    }

    Q_INVOKABLE void hidePersonById(qint64 cid) {
        if (cid < 0 || activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        personPathsCache_.remove(cid);
        if (selectedPersonClusterId_ == cid) {
            loadingPersonClusterId_ = -1;
            selectedPersonClusterId_ = -1;
            personFilterPaths_.clear();
        }
        send({{"type", "ai_hide_person"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"cluster_id", cid}, {"hidden", true}});
        emit filterChanged();
        emit aiChanged();
        rebuildFiltered();
    }

    Q_INVOKABLE void unassignPhotosFromPerson(const QStringList& paths) {
        if (selectedPersonClusterId_ < 0 || paths.isEmpty() || activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        const qint64 cid = selectedPersonClusterId_;
        personPathsCache_.remove(cid);
        faceAvatars_.remove(cid);
        requestedAvatars_.remove(cid);
        QJsonArray arr;
        for (const auto& p : paths) {
            personFilterPaths_.remove(p);
            arr.append(p);
        }
        send({{"type", "ai_unassign_face"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"cluster_id", cid}, {"remote_paths", arr}});
        emit aiChanged();
        rebuildFiltered();
    }

    Q_INVOKABLE void reassignPhotosPersonAt(int otherIdx, const QStringList& paths) {
        if (selectedPersonClusterId_ < 0 || paths.isEmpty() || activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        int cur = 0;
        for (const auto& v : aiPeople_) {
            const QVariantMap m = v.toMap();
            const qint64 tid = m["cluster_id"].toLongLong();
            if (tid == selectedPersonClusterId_) continue;
            if (cur == otherIdx) {
                const qint64 src = selectedPersonClusterId_;
                personPathsCache_.remove(src);
                personPathsCache_.remove(tid);
                faceAvatars_.remove(src);
                requestedAvatars_.remove(src);
                QJsonArray arr;
                for (const auto& p : paths) {
                    personFilterPaths_.remove(p);
                    arr.append(p);
                }
                send({{"type", "ai_reassign_face"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"source_cluster_id", src}, {"target_cluster_id", tid}, {"remote_paths", arr}});
                emit aiChanged();
                rebuildFiltered();
                return;
            }
            cur++;
            if (cur >= 200) break;
        }
    }

    Q_INVOKABLE void selectPersonAtIndex(int idx) {
        if (idx <= 0 || idx - 1 >= qMin(int(aiPeople_.size()), 200)) {
            loadingPersonClusterId_ = -1;
            selectedPersonClusterId_ = -1;
            personFilterPaths_.clear();
            emit filterChanged();
            emit aiChanged();
            rebuildFiltered();
            return;
        }
        const qint64 cid = aiPeople_[idx - 1].toMap()["cluster_id"].toLongLong();
        if (personPathsCache_.contains(cid)) {
            loadingPersonClusterId_ = -1;
            selectedPersonClusterId_ = cid;
            personFilterPaths_ = personPathsCache_.value(cid);
            emit filterChanged();
            emit aiChanged();
            rebuildFiltered();
            return;
        }
        loadingPersonClusterId_ = cid;
        if (!activeUdid_.isEmpty() && !backupDir_.isEmpty()) {
            send({{"type", "ai_person_photos"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"cluster_id", cid}});
        }
    }

    Q_INVOKABLE QString selectedPersonName() const {
        for (const auto& v : aiPeople_) {
            const QVariantMap m = v.toMap();
            if (m["cluster_id"].toLongLong() == selectedPersonClusterId_) return m["name"].toString();
        }
        return QString();
    }

    Q_INVOKABLE void renameSelectedPerson(const QString& newName) {
        const QString trimmed = newName.trimmed();
        if (selectedPersonClusterId_ < 0 || trimmed.isEmpty() || activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        send({{"type", "ai_rename_person"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"cluster_id", selectedPersonClusterId_}, {"name", trimmed}});
    }

    Q_INVOKABLE QStringList mergeTargetLabels() const {
        QStringList out;
        for (const auto& v : aiPeople_) {
            const QVariantMap m = v.toMap();
            if (m["cluster_id"].toLongLong() != selectedPersonClusterId_) {
                out.append(QString("%1 (%2)").arg(personDisplayName(m)).arg(m["photo_count"].toInt()));
                if (out.size() >= 200) break;
            }
        }
        return out;
    }

    Q_INVOKABLE void mergeSelectedPersonAt(int otherIdx) {
        if (selectedPersonClusterId_ < 0 || activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        int cur = 0;
        for (const auto& v : aiPeople_) {
            const QVariantMap m = v.toMap();
            const qint64 tid = m["cluster_id"].toLongLong();
            if (tid == selectedPersonClusterId_) continue;
            if (cur == otherIdx) {
                const qint64 src = selectedPersonClusterId_;
                personPathsCache_.remove(src);
                personPathsCache_.remove(tid);
                loadingPersonClusterId_ = tid;
                send({{"type", "ai_merge_people"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"source_cluster_id", src}, {"target_cluster_id", tid}});
                send({{"type", "ai_person_photos"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"cluster_id", tid}});
                return;
            }
            cur++;
            if (cur >= 200) break;
        }
    }

    Q_INVOKABLE void hideSelectedPerson() {
        if (selectedPersonClusterId_ < 0 || activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        const qint64 cid = selectedPersonClusterId_;
        personPathsCache_.remove(cid);
        loadingPersonClusterId_ = -1;
        selectedPersonClusterId_ = -1;
        personFilterPaths_.clear();
        send({{"type", "ai_hide_person"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"cluster_id", cid}, {"hidden", true}});
        emit filterChanged();
        emit aiChanged();
        rebuildFiltered();
    }

    Q_INVOKABLE void clearAiIndex() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        aiIndexedCount_ = 0;
        aiVideoIndexedCount_ = 0;
        aiPeopleCount_ = 0;
        aiPeople_.clear();
        activeSection_ = QStringLiteral("photos");
        selectedPersonClusterId_ = -1;
        loadingPersonClusterId_ = -1;
        places_.clear();
        selectedPlace_.clear();
        didRescanForPlaces_ = false;
        personFilterPaths_.clear();
        personPathsCache_.clear();
        faceAvatars_.clear();
        requestedAvatars_.clear();
        aiDbBytes_ = 0;
        aiSearchQuery_.clear();
        aiSearchScores_.clear();
        aiSearchTimestamps_.clear();
        send({{"type", "ai_clear_index"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}});
        rebuildFiltered();
        emit filterChanged();
        emit aiChanged();
    }

    Q_INVOKABLE void acceptAiPrompt() {
        setAiEnabled(true);
    }

    Q_INVOKABLE void dismissAiPrompt() {
        aiPromptDismissed_ = true;
        saveBoolPref("ai_prompt_dismissed", true);
        emit aiChanged();
    }

    Q_INVOKABLE void deleteAiModels() {
        aiEnabled_ = false;
        aiPromptDismissed_ = true;
        aiReady_ = false;
        aiModelsBytes_ = 0;
        aiDownloading_ = false;
        aiDownloadFraction_ = 0.0;
        aiDownloadDetail_.clear();
        aiIndexing_ = false;
        aiSearchQuery_.clear();
        aiSearchScores_.clear();
        aiSearchTimestamps_.clear();
        selectedPersonClusterId_ = -1;
        personFilterPaths_.clear();
        saveBoolPref("ai_enabled", false);
        saveBoolPref("ai_prompt_dismissed", true);
        QJsonObject cmd{{"type", "ai_delete_models"}, {"udid", activeUdid_.isEmpty() ? QStringLiteral("global") : activeUdid_}};
        if (!backupDir_.isEmpty()) cmd["backup_dir"] = backupDir_;
        send(cmd);
        rebuildFiltered();
        emit filterChanged();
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

    Q_INVOKABLE void previewSelected() {
        const QString dn = selectedItem_["dest_name"].toString();
        if (!backupDir_.isEmpty() && !dn.isEmpty()) {
            const QString full = backupDir_ + "/" + dn;
            if (QFileInfo::exists(full)) QDesktopServices::openUrl(QUrl::fromLocalFile(full));
        }
    }

    Q_INVOKABLE void revealSelected() {
        const QString dn = selectedItem_["dest_name"].toString();
        if (!backupDir_.isEmpty() && !dn.isEmpty()) {
            const QFileInfo fi(backupDir_ + "/" + dn);
            QDesktopServices::openUrl(QUrl::fromLocalFile(fi.exists() ? fi.absolutePath() : backupDir_));
        } else {
            revealBackupDir();
        }
    }

    Q_INVOKABLE void quickVerify() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        send({{"type", "verify_backup"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"prune_orphan_aae", pruneAae_}, {"sample_limit", 200}});
    }
    Q_INVOKABLE void mirrorTo(const QString& destDir) {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty() || destDir.isEmpty()) return;
        send({{"type", "mirror_backup"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"dest_dir", destDir}});
    }
    Q_INVOKABLE void listSkippedFiles() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        send({{"type", "ai_list_skipped"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}});
    }
    Q_INVOKABLE void findNearDuplicates() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        send({{"type", "ai_find_duplicates"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"min_similarity", 0.96}, {"max_window_secs", 86400}});
    }
    Q_INVOKABLE void exportPathsTo(const QString& destDir, const QStringList& paths) {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty() || destDir.isEmpty() || paths.isEmpty()) return;
        QJsonArray arr;
        for (const auto& p : paths) arr.append(p);
        send({{"type", "export_files"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"dest_dir", destDir}, {"remote_paths", arr}});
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
    void placesChanged();
    void updateChanged();
    void settingsChanged();
    void aiChanged();

private:
    static QString prefPath(const QString& name) {
        QString dir = QStandardPaths::writableLocation(QStandardPaths::AppDataLocation);
        QDir().mkpath(dir);
        return dir + "/" + name;
    }

    static bool loadBoolPref(const QString& name, bool defVal) {
        QFile f(prefPath(name));
        if (f.open(QIODevice::ReadOnly)) {
            return QString::fromUtf8(f.readAll()).trimmed() == "1";
        }
        return defVal;
    }

    static void saveBoolPref(const QString& name, bool val) {
        QFile f(prefPath(name));
        if (f.open(QIODevice::WriteOnly)) {
            f.write(val ? "1" : "0");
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
        aiEnabled_ = loadBoolPref("ai_enabled", false);
        aiPromptDismissed_ = loadBoolPref("ai_prompt_dismissed", false);
        aiFacesEnabled_ = loadBoolPref("ai_faces_enabled", true);
        aiVideosEnabled_ = loadBoolPref("ai_videos_enabled", true);
        aiPackId_ = configs_["_prefs"].toObject()["ai_pack_id"].toString("light");
        if (aiPackId_ != "accurate" && aiPackId_ != "ultra") aiPackId_ = QStringLiteral("light");
    }

    void saveStringPref(const QString& key, const QString& val) {
        QJsonObject prefs = configs_["_prefs"].toObject();
        prefs[key] = val;
        configs_["_prefs"] = prefs;
        QFile f(configPath());
        if (f.open(QIODevice::WriteOnly)) {
            f.write(QJsonDocument(configs_).toJson(QJsonDocument::Indented));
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
        const bool useAi = aiEnabled_ && aiReady_ && (aiIndexedCount_ > 0 || aiVideoIndexedCount_ > 0)
            && qTrim.size() >= 2 && aiSearchQuery_ == qTrim && !aiSearchScores_.isEmpty();
        const bool inPersonDetail = activeSection_ == "people" && selectedPersonClusterId_ >= 0;
        for (const auto& v : items_) {
            QVariantMap m = v.toMap();
            const QString status = m["status"].toString();
            const QString rp = m["remote_path"].toString();
            if (inPersonDetail && !personFilterPaths_.contains(rp)) continue;
            if (!inPersonDetail && !selectedPlace_.isEmpty() && m["location"].toString() != selectedPlace_) continue;
            const bool isAae = m["file_name"].toString().endsWith(QStringLiteral(".aae"), Qt::CaseInsensitive);
            if (inPersonDetail) {
                if (isAae) continue;
            } else if (filterMode_ == "aae") {
                if (!isAae) continue;
            } else if (filterMode_ == "failed") {
                if (status != "failed") continue;
            } else {
                if (isAae) continue;
                if (filterMode_ != "all" && status != filterMode_) continue;
            }
            if (!q.isEmpty()) {
                const bool nameHit = m["file_name"].toString().toLower().contains(q);
                const bool locHit = m["location"].toString().toLower().contains(q);
                const bool aiHit = useAi && aiSearchScores_.contains(rp);
                if (!nameHit && !locHit && !aiHit) continue;
            }
            m["thumb_path"] = thumbs_.value(rp);
            m["match_timestamp_ms"] = aiSearchTimestamps_.contains(rp) ? QVariant::fromValue(aiSearchTimestamps_.value(rp)) : QVariant(-1);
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
                if (aScore != bScore) return aScore > bScore;
                return a["mtime_secs"].toLongLong() > b["mtime_secs"].toLongLong();
            });
        } else {
            std::sort(filteredItems_.begin(), filteredItems_.end(), [this](const QVariant& va, const QVariant& vb) {
                const QVariantMap a = va.toMap();
                const QVariantMap b = vb.toMap();
                if (sortMode_ == "oldest") {
                    const qint64 am = a["mtime_secs"].toLongLong(), bm = b["mtime_secs"].toLongLong();
                    if (am != bm) return am < bm;
                } else if (sortMode_ == "name") {
                    return QString::compare(a["file_name"].toString(), b["file_name"].toString(), Qt::CaseInsensitive) < 0;
                } else if (sortMode_ == "largest") {
                    const qint64 as = a["size"].toLongLong(), bs = b["size"].toLongLong();
                    if (as != bs) return as > bs;
                } else {
                    const qint64 am = a["mtime_secs"].toLongLong(), bm = b["mtime_secs"].toLongLong();
                    if (am != bm) return am > bm;
                }
                return QString::compare(a["file_name"].toString(), b["file_name"].toString(), Qt::CaseInsensitive) < 0;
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
            aiDbPackId_ = ev["db_pack_id"].toString();
            aiLightReady_ = ev["light_ready"].toBool(aiLightReady_);
            aiAccurateReady_ = ev["accurate_ready"].toBool(aiAccurateReady_);
            aiUltraReady_ = ev["ultra_ready"].toBool(aiUltraReady_);
            aiLightBytes_ = ev["light_bytes"].toDouble(aiLightBytes_);
            aiAccurateBytes_ = ev["accurate_bytes"].toDouble(aiAccurateBytes_);
            aiUltraBytes_ = ev["ultra_bytes"].toDouble(aiUltraBytes_);
            aiIndexedCount_ = ev["indexed_count"].toInt(0);
            aiTotalCount_ = ev["total_count"].toInt(0);
            aiVideoIndexedCount_ = ev["video_indexed_count"].toInt(0);
            aiVideoTotalCount_ = ev["video_total_count"].toInt(0);
            aiPeopleCount_ = ev["people_count"].toInt(0);
            aiDbBytes_ = ev["ai_db_bytes"].toDouble(0.0);
            aiIndexing_ = ev["indexing"].toBool(false);
            aiDownloading_ = false;
            aiDownloadFraction_ = 0.0;
            emit aiChanged();
        } else if (type == "ai_download_progress") {
            const double rawDl = ev["downloaded_bytes"].toDouble(0.0);
            const double rawTot = ev["total_bytes"].toDouble(0.0);
            const double dl = rawDl / (1024.0 * 1024.0);
            const double tot = rawTot / (1024.0 * 1024.0);
            const QString file = ev["file"].toString();
            aiDownloading_ = true;
            aiDownloadFraction_ = rawTot > 0.0 ? qBound(0.0, rawDl / rawTot, 1.0) : 0.0;
            aiDownloadDetail_ = QString("Downloading %1: %2 / %3 MB").arg(file).arg(dl, 0, 'f', 1).arg(tot, 0, 'f', 1);
            emit aiChanged();
        } else if (type == "ai_download_complete") {
            aiDownloading_ = false;
            aiDownloadFraction_ = 0.0;
            aiDownloadDetail_.clear();
            aiReady_ = ev["ready"].toBool(false);
            aiModelsBytes_ = ev["models_bytes"].toDouble(0.0);
            aiLightReady_ = ev["light_ready"].toBool(aiLightReady_);
            aiAccurateReady_ = ev["accurate_ready"].toBool(aiAccurateReady_);
            if (!activeUdid_.isEmpty() && !backupDir_.isEmpty()) {
                send({{"type", "ai_status"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"pack_id", aiPackId_}});
                send({{"type", "ai_list_people"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}});
            send({{"type", "index_places"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}});
            }
            emit aiChanged();
        } else if (type == "ai_index_progress") {
            aiIndexing_ = true;
            aiIndexDone_ = ev["indexed"].toInt(0);
            aiIndexTotal_ = ev["total"].toInt(0);
            emit aiChanged();
        } else if (type == "ai_index_complete") {
            aiIndexing_ = false;
            aiIndexedCount_ = ev["indexed"].toInt(0);
            aiTotalCount_ = ev["total"].toInt(0);
            aiVideoIndexedCount_ = ev["video_indexed"].toInt(0);
            aiVideoTotalCount_ = ev["video_total"].toInt(0);
            aiPeopleCount_ = ev["people_count"].toInt(0);
            aiIndexDone_ = aiIndexedCount_ + aiVideoIndexedCount_;
            aiIndexTotal_ = aiTotalCount_ + aiVideoTotalCount_;
            aiDbBytes_ = ev["ai_db_bytes"].toDouble(0.0);
            const int failed = ev["failed"].toInt(0);
            const bool cancelled = ev["cancelled"].toBool(false);
            if (!cancelled && failed > 0) {
                aiUnindexedDismissed_ = true;
                QStringList samples;
                for (const auto& s : ev["failed_samples"].toArray()) {
                    if (!s.toString().isEmpty()) samples.append(s.toString());
                }
                const QString detail = samples.isEmpty() ? QString() : QString(" (%1)").arg(samples.join(", "));
                aiNoticeMessage_ = QString("AI indexing skipped %1 unreadable file(s)%2").arg(failed).arg(detail);
                statusLine_ = aiNoticeMessage_;
                emit statusChanged();
            } else if (!cancelled && (aiIndexedCount_ < aiTotalCount_ || aiVideoIndexedCount_ < aiVideoTotalCount_)) {
                aiUnindexedDismissed_ = true;
                aiNoticeMessage_ = QStringLiteral("Some backed-up items could not be AI indexed.");
                statusLine_ = aiNoticeMessage_;
                emit statusChanged();
            }
            if (!activeUdid_.isEmpty() && !backupDir_.isEmpty()) {
                send({{"type", "ai_list_people"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}});
            send({{"type", "index_places"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}});
            }
            emit aiChanged();
        } else if (type == "ai_people_list") {
            aiPeople_.clear();
            bool stillExists = false;
            for (const auto& v : ev["people"].toArray()) {
                const QVariantMap m = v.toObject().toVariantMap();
                if (m["cluster_id"].toLongLong() == selectedPersonClusterId_) stillExists = true;
                aiPeople_.append(m);
            }
            aiPeopleCount_ = aiPeople_.size();
            if (selectedPersonClusterId_ >= 0 && !stillExists) {
                selectedPersonClusterId_ = -1;
                personFilterPaths_.clear();
                rebuildFiltered();
                emit filterChanged();
            } else if (selectedPersonClusterId_ >= 0 && !activeUdid_.isEmpty() && !backupDir_.isEmpty()) {
                send({{"type", "ai_person_photos"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"cluster_id", selectedPersonClusterId_}});
            }
            if (activeSection_ == "people" && selectedPersonClusterId_ < 0) {
                requestPeopleAvatars();
            }
            emit aiChanged();
        } else if (type == "ai_face_avatar_ready") {
            const qint64 cid = ev["cluster_id"].toInteger(-1);
            const QString path = ev["avatar_path"].toString();
            if (cid >= 0 && !path.isEmpty()) {
                requestedAvatars_.remove(cid);
                faceAvatars_.insert(cid, path);
                emit aiChanged();
            }
        } else if (type == "ai_person_photos") {
            const qint64 cid = ev["cluster_id"].toInteger(-1);
            if (cid >= 0) {
                QSet<QString> set;
                for (const auto& v : ev["remote_paths"].toArray()) {
                    set.insert(v.toString());
                }
                personPathsCache_.insert(cid, set);
                if (cid == loadingPersonClusterId_ || cid == selectedPersonClusterId_) {
                    loadingPersonClusterId_ = -1;
                    selectedPersonClusterId_ = cid;
                    personFilterPaths_ = set;
                    emit filterChanged();
                    emit aiChanged();
                    rebuildFiltered();
                }
            }
        } else if (type == "ai_search_results") {
            aiSearchScores_.clear();
            aiSearchTimestamps_.clear();
            aiSearchQuery_ = ev["query"].toString();
            for (const auto& v : ev["matches"].toArray()) {
                const QJsonObject m = v.toObject();
                const QString rp = m["remote_path"].toString();
                if (!rp.isEmpty()) {
                    aiSearchScores_[rp] = m["score"].toDouble(0.0);
                    if (!m["timestamp_ms"].isNull()) {
                        aiSearchTimestamps_[rp] = m["timestamp_ms"].toInteger(0);
                    }
                }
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
        } else if (type == "mirror_complete") {
            statusLine_ = QString("Mirror done: %1 copied, %2 already present, %3 failed")
                .arg(ev["copied_count"].toInt(0)).arg(ev["skipped_count"].toInt(0)).arg(ev["failed_count"].toInt(0));
            emit statusChanged();
        } else if (type == "export_complete") {
            statusLine_ = QString("Exported %1 file(s)").arg(ev["exported_count"].toInt(0));
            emit statusChanged();
        } else if (type == "ai_skipped_list") {
            QStringList lines;
            for (const auto& v : ev["items"].toArray()) {
                const QJsonObject o = v.toObject();
                lines.append(QString("%1 (%2)").arg(o["rel_path"].toString(), o["reason"].toString()));
            }
            importAlertText_ = lines.isEmpty() ? QStringLiteral("No unreadable files recorded.") : lines.join("\n");
            emit statusChanged();
        } else if (type == "places_list") {
            places_.clear();
            const QJsonArray arr = ev["places"].toArray();
            if (!arr.isEmpty()) {
                QVariantMap allOpt;
                allOpt["label"] = QStringLiteral("All Places");
                allOpt["name"] = QString();
                places_.append(allOpt);
                bool foundSel = selectedPlace_.isEmpty();
                for (const auto& v : arr) {
                    const QJsonObject o = v.toObject();
                    const QString name = o["name"].toString();
                    const int count = o["count"].toInt(0);
                    if (name.isEmpty()) continue;
                    QVariantMap opt;
                    opt["label"] = QString("%1 (%2)").arg(name).arg(count);
                    opt["name"] = name;
                    places_.append(opt);
                    if (name == selectedPlace_) foundSel = true;
                }
                if (!foundSel) selectedPlace_.clear();
            } else {
                selectedPlace_.clear();
            }
            emit placesChanged();
            bool anyLoc = false;
            for (const auto& v : items_) {
                if (!v.toMap()["location"].toString().isEmpty()) {
                    anyLoc = true;
                    break;
                }
            }
            if (!arr.isEmpty() && !items_.isEmpty() && !anyLoc && !didRescanForPlaces_) {
                didRescanForPlaces_ = true;
                scan();
            }
        } else if (type == "ai_duplicates_list") {
            QStringList lines;
            for (const auto& g : ev["groups"].toArray()) {
                QStringList names;
                for (const auto& it : g.toObject()["items"].toArray()) {
                    names.append(it.toObject()["dest_name"].toString());
                }
                if (names.size() > 1) lines.append(names.join("  ≈  "));
            }
            importAlertText_ = lines.isEmpty() ? QStringLiteral("No near-duplicates found.") : lines.join("\n");
            emit statusChanged();
        } else if (type == "update_status") {
            updateChecking_ = false;
            updateAvailable_ = ev["update_available"].toBool(false);
            updateLatestVersion_ = ev["latest_version"].toString();
            updateReleaseNotes_ = ev["release_notes"].toString();
            updateAssetName_ = ev["asset_name"].toString();
            updateAssetUrl_ = ev["asset_url"].toString();
            updatePackageType_ = ev["package_type"].toString();
            updatePackageLabel_ = ev["package_label"].toString();
            updateStatusText_ = updateAvailable_
                ? QString("Update available: v%1 (%2)").arg(updateLatestVersion_, updatePackageLabel_)
                : (!updateLatestVersion_.isEmpty() ? QString("Up to date (v%1)").arg(updateLatestVersion_) : QString());
            emit updateChanged();
        } else if (type == "update_progress") {
            const double dl = ev["downloaded_bytes"].toDouble(0.0);
            const double tot = ev["total_bytes"].toDouble(0.0);
            updateDownloading_ = true;
            updateProgress_ = tot > 0.0 ? qBound(0.0, dl / tot, 1.0) : 0.0;
            updateStatusText_ = tot > 0.0
                ? QString("Downloading update: %1 / %2 MB").arg(dl / (1024.0 * 1024.0), 0, 'f', 1).arg(tot / (1024.0 * 1024.0), 0, 'f', 1)
                : QStringLiteral("Downloading update...");
            emit updateChanged();
        } else if (type == "update_ready_to_relaunch") {
            updateDownloading_ = false;
            updateProgress_ = 1.0;
            updateStatusText_ = ev["message"].toString();
            emit updateChanged();
            const QString rp = ev["relaunch_path"].toString();
            if (!rp.isEmpty()) {
                QProcess::startDetached(rp, QStringList());
                QTimer::singleShot(350, qApp, &QCoreApplication::quit);
            }
        } else if (type == "error") {
            const bool wasUpdate = updateChecking_ || updateDownloading_;
            updateChecking_ = false;
            updateDownloading_ = false;
            const QString msg = ev["message"].toString();
            if (wasUpdate) {
                updateStatusText_ = msg;
                emit updateChanged();
            }
            const bool wasAiBusy = aiDownloading_ || aiIndexing_;
            aiDownloading_ = false;
            aiIndexing_ = false;
            if (wasAiBusy) aiNoticeMessage_ = QString("AI error: %1").arg(msg);
            emit aiChanged();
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
    QString sortMode_{"newest"};
    QVariantList places_;
    QString selectedPlace_;
    bool didRescanForPlaces_{false};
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
    bool aiFacesEnabled_{true};
    bool aiVideosEnabled_{true};
    QString aiPackId_{"light"};
    QString aiDbPackId_;
    QString pendingPackSwitch_;
    bool aiLightReady_{false};
    bool aiAccurateReady_{false};
    bool aiUltraReady_{false};
    double aiLightBytes_{0.0};
    double aiAccurateBytes_{0.0};
    double aiUltraBytes_{0.0};
    bool aiPromptDismissed_{false};
    bool aiReady_{false};
    double aiModelsBytes_{0.0};
    bool aiDownloading_{false};
    double aiDownloadFraction_{0.0};
    QString aiDownloadDetail_;
    int aiIndexedCount_{0};
    int aiTotalCount_{0};
    int aiVideoIndexedCount_{0};
    int aiVideoTotalCount_{0};
    int aiPeopleCount_{0};
    int aiIndexDone_{0};
    int aiIndexTotal_{0};
    double aiDbBytes_{0.0};
    bool aiIndexing_{false};
    bool aiUnindexedDismissed_{false};
    QString aiNoticeMessage_;
    QVariantList aiPeople_;
    QString activeSection_{"photos"};
    QString peopleSearch_;
    bool peopleShowSingle_{false};
    QHash<qint64, QString> faceAvatars_;
    QSet<qint64> requestedAvatars_;
    qint64 selectedPersonClusterId_{-1};
    qint64 loadingPersonClusterId_{-1};
    QSet<QString> personFilterPaths_;
    QHash<qint64, QSet<QString>> personPathsCache_;
    QString aiSearchQuery_;
    QHash<QString, double> aiSearchScores_;
    QHash<QString, qint64> aiSearchTimestamps_;
    bool updateChecking_{false};
    bool updateAvailable_{false};
    QString updateLatestVersion_;
    QString updateReleaseNotes_;
    QString updateAssetName_;
    QString updateAssetUrl_;
    QString updatePackageType_;
    QString updatePackageLabel_;
    bool updateDownloading_{false};
    double updateProgress_{0.0};
    QString updateStatusText_;
};

int main(int argc, char** argv) {
    QGuiApplication app(argc, argv);
    app.setOrganizationName("UniversalPhotoBackup");
    app.setApplicationName("UniversalPhotoBackup");
#ifdef APP_VERSION
    app.setApplicationVersion(QStringLiteral(APP_VERSION));
#else
    app.setApplicationVersion(QStringLiteral("0.4.0"));
#endif
    QQuickStyle::setStyle("org.kde.desktop");

    WorkerBridge bridge;
    QQmlApplicationEngine engine;
    engine.rootContext()->setContextProperty("bridge", &bridge);
    engine.load(QUrl(QStringLiteral("qrc:/Main.qml")));
    if (engine.rootObjects().isEmpty()) return 1;
    return app.exec();
}

#include "main.moc"
