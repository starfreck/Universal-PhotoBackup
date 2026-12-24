#include <QCoreApplication>
#include <QDesktopServices>
#include <QFile>
#include <QGuiApplication>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QProcess>
#include <QQmlApplicationEngine>
#include <QQmlContext>
#include <QQuickStyle>
#include <QUrl>
#include <QVariantList>
#include <QVariantMap>

class WorkerBridge : public QObject {
    Q_OBJECT
    Q_PROPERTY(QVariantList devices READ devices NOTIFY devicesChanged)
    Q_PROPERTY(QVariantList items READ items NOTIFY itemsChanged)
    Q_PROPERTY(QString statusLine READ statusLine NOTIFY statusChanged)
    Q_PROPERTY(bool isRunning READ isRunning NOTIFY runningChanged)
    Q_PROPERTY(QString backupDir READ backupDir WRITE setBackupDir NOTIFY settingsChanged)
    Q_PROPERTY(bool autoBackup READ autoBackup WRITE setAutoBackup NOTIFY settingsChanged)
    Q_PROPERTY(bool includeVideos READ includeVideos WRITE setIncludeVideos NOTIFY settingsChanged)
    Q_PROPERTY(bool includeAae READ includeAae WRITE setIncludeAae NOTIFY settingsChanged)
    Q_PROPERTY(bool pruneAae READ pruneAae WRITE setPruneAae NOTIFY settingsChanged)

public:
    explicit WorkerBridge(QObject* parent = nullptr) : QObject(parent) {
        connect(&worker_, &QProcess::readyReadStandardOutput, this, [this]() {
            while (worker_.canReadLine()) {
                auto doc = QJsonDocument::fromJson(worker_.readLine().trimmed());
                if (doc.isObject()) handleEvent(doc.object());
            }
        });
        worker_.start(workerBinary());
        refreshDevices();
    }

    ~WorkerBridge() override {
        if (worker_.state() != QProcess::NotRunning) {
            worker_.write("{\"type\":\"shutdown\"}\n");
            worker_.waitForFinished(500);
            worker_.kill();
        }
    }

    QVariantList devices() const { return devices_; }
    QVariantList items() const { return items_; }
    QString statusLine() const { return statusLine_; }
    bool isRunning() const { return isRunning_; }
    QString backupDir() const { return backupDir_; }
    bool autoBackup() const { return autoBackup_; }
    bool includeVideos() const { return includeVideos_; }
    bool includeAae() const { return includeAae_; }
    bool pruneAae() const { return pruneAae_; }

    void setBackupDir(const QString& v) {
        if (v.isEmpty() || activeUdid_.isEmpty()) return;
        QProcess lock;
        lock.start(workerBinary(), {"--lock-folder", v, activeUdid_});
        lock.waitForFinished(3000);
        if (lock.exitCode() != 0) {
            statusLine_ = QString::fromUtf8(lock.readAllStandardError()).trimmed();
            if (statusLine_.isEmpty()) statusLine_ = "Folder is locked to a different iPhone";
            emit statusChanged();
            return;
        }
        backupDir_ = v;
        emit settingsChanged();
        scan();
    }
    void setAutoBackup(bool v) { autoBackup_ = v; emit settingsChanged(); }
    void setIncludeVideos(bool v) { includeVideos_ = v; emit settingsChanged(); scan(); }
    void setIncludeAae(bool v) { includeAae_ = v; emit settingsChanged(); scan(); }
    void setPruneAae(bool v) { pruneAae_ = v; emit settingsChanged(); }

    Q_INVOKABLE void refreshDevices() {
        QProcess p;
        p.start(workerBinary(), {"--list-devices"});
        p.waitForFinished(3000);
        auto arr = QJsonDocument::fromJson(p.readAllStandardOutput()).array();
        devices_.clear();
        for (const auto& v : arr) {
            auto obj = v.toObject();
            devices_.append(obj.toVariantMap());
            if (activeUdid_.isEmpty()) activeUdid_ = obj["udid"].toString();
        }
        emit devicesChanged();
    }

    Q_INVOKABLE void selectDevice(const QString& udid) {
        activeUdid_ = udid;
        scan();
    }

    Q_INVOKABLE void scan() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        send({{"type", "scan"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"include_videos", includeVideos_}, {"include_aae", includeAae_}});
    }

    Q_INVOKABLE void startBackup() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        isRunning_ = true;
        emit runningChanged();
        send({{"type", "start_backup"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"include_videos", includeVideos_}, {"include_aae", includeAae_}});
    }

    Q_INVOKABLE void cancel() {
        send({{"type", "cancel"}});
        isRunning_ = false;
        emit runningChanged();
    }

    Q_INVOKABLE void verify() {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        isRunning_ = true;
        emit runningChanged();
        send({{"type", "verify_backup"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"prune_orphan_aae", pruneAae_}});
    }

    Q_INVOKABLE void importFolder(const QUrl& folderUrl) {
        if (activeUdid_.isEmpty() || backupDir_.isEmpty()) return;
        isRunning_ = true;
        emit runningChanged();
        send({{"type", "import_folder"}, {"udid", activeUdid_}, {"backup_dir", backupDir_}, {"source_dir", folderUrl.toLocalFile()}, {"include_videos", includeVideos_}, {"include_aae", includeAae_}});
    }

    Q_INVOKABLE void revealBackupDir() {
        if (!backupDir_.isEmpty()) QDesktopServices::openUrl(QUrl::fromLocalFile(backupDir_));
    }

signals:
    void devicesChanged();
    void itemsChanged();
    void statusChanged();
    void runningChanged();
    void settingsChanged();

private:
    static QString workerBinary() {
        QString beside = QCoreApplication::applicationDirPath() + "/backup-worker";
        return QFile::exists(beside) ? beside : QStringLiteral("backup-worker");
    }

    void send(const QJsonObject& obj) {
        if (worker_.state() == QProcess::Running) {
            worker_.write(QJsonDocument(obj).toJson(QJsonDocument::Compact) + "\n");
        }
    }

    void handleEvent(const QJsonObject& ev) {
        const QString type = ev["type"].toString();
        if (type == "scan_complete") {
            items_.clear();
            for (const auto& v : ev["items"].toArray()) items_.append(v.toObject().toVariantMap());
            statusLine_ = QString("%1 items • %2 pending").arg(ev["total_files"].toInt()).arg(ev["pending_files"].toInt());
            emit itemsChanged();
            emit statusChanged();
        } else if (type == "backup_complete" || type == "verify_complete" || type == "import_complete") {
            isRunning_ = false;
            statusLine_ = QString("Finished: %1").arg(type);
            emit runningChanged();
            emit statusChanged();
        } else if (type == "deleted_from_disk") {
            const QString rp = ev["remote_path"].toString();
            for (qsizetype i = items_.size() - 1; i >= 0; --i) {
                if (items_[i].toMap()["remote_path"].toString() == rp) {
                    items_.removeAt(i);
                }
            }
            emit itemsChanged();
            scan();
        } else if (type == "error") {
            isRunning_ = false;
            statusLine_ = ev["message"].toString();
            emit runningChanged();
            emit statusChanged();
        }
    }

    QProcess worker_;
    QVariantList devices_;
    QVariantList items_;
    QString activeUdid_;
    QString backupDir_;
    QString statusLine_{"Ready"};
    bool isRunning_{false};
    bool autoBackup_{false};
    bool includeVideos_{true};
    bool includeAae_{false};
    bool pruneAae_{true};
};

int main(int argc, char** argv) {
    QGuiApplication app(argc, argv);
    QQuickStyle::setStyle("org.kde.desktop");

    WorkerBridge bridge;
    QQmlApplicationEngine engine;
    engine.rootContext()->setContextProperty("bridge", &bridge);
    engine.load(QUrl(QStringLiteral("qrc:/Main.qml")));
    if (engine.rootObjects().isEmpty()) return 1;
    return app.exec();
}

#include "main.moc"
