/*
 * Midnight PDM — KDE Dolphin context-menu plugin implementation.
 */

#include "pdmfileitemaction.h"

#include <QAction>
#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QJsonDocument>
#include <QJsonObject>
#include <QJsonArray>
#include <QLocalSocket>
#include <QProcess>
#include <QStandardPaths>
#include <QUrl>
#include <QWidget>

#include <KFileItemListProperties>
#include <KLocalizedString>
#include <KPluginFactory>

PdmFileItemAction::PdmFileItemAction(QObject *parent, const KPluginMetaData &metaData, const QVariantList &args)
    : KAbstractFileItemActionPlugin(parent)
{
    Q_UNUSED(metaData)
    Q_UNUSED(args)
}

PdmFileItemAction::~PdmFileItemAction() = default;

QString PdmFileItemAction::daemonSocketPath() const
{
    // Must match pdm-ipc socket_path(): $XDG_RUNTIME_DIR/pdm-daemon-<user>.sock
    const QString user = qEnvironmentVariable("USER", qEnvironmentVariable("USERNAME", QStringLiteral("user")));
    QString base = qEnvironmentVariable("XDG_RUNTIME_DIR");
    if (base.isEmpty()) {
        base = QDir::tempPath();
    }
    return base + QStringLiteral("/pdm-daemon-") + user + QStringLiteral(".sock");
}

namespace {
// Length-prefixed JSON framing, same as crates/pdm-ipc/src/transport.rs
QJsonObject ipcCall(const QString &socketPath, const QJsonObject &request, int timeoutMs)
{
    QLocalSocket sock;
    sock.connectToServer(socketPath);
    if (!sock.waitForConnected(timeoutMs)) {
        return {};
    }
    const QByteArray payload = QJsonDocument(request).toJson(QJsonDocument::Compact);
    QByteArray frame;
    frame.append(static_cast<char>((payload.size() >> 0) & 0xff));
    frame.append(static_cast<char>((payload.size() >> 8) & 0xff));
    frame.append(static_cast<char>((payload.size() >> 16) & 0xff));
    frame.append(static_cast<char>((payload.size() >> 24) & 0xff));
    frame.append(payload);
    if (sock.write(frame) != frame.size() || !sock.waitForBytesWritten(timeoutMs)) {
        return {};
    }
    if (!sock.waitForReadyRead(timeoutMs)) {
        return {};
    }
    QByteArray lenBuf = sock.read(4);
    while (lenBuf.size() < 4 && sock.waitForReadyRead(50)) {
        lenBuf.append(sock.read(4 - lenBuf.size()));
    }
    if (lenBuf.size() < 4) {
        return {};
    }
    const quint32 len = quint32(quint8(lenBuf[0])) | (quint32(quint8(lenBuf[1])) << 8)
                      | (quint32(quint8(lenBuf[2])) << 16) | (quint32(quint8(lenBuf[3])) << 24);
    QByteArray body;
    while (body.size() < int(len) && sock.waitForReadyRead(200)) {
        body.append(sock.read(len - body.size()));
    }
    if (body.size() < int(len)) {
        return {};
    }
    return QJsonDocument::fromJson(body).object();
}

QString readVaultRoot()
{
    // Minimal TOML scrape for vault_path = "..."
    const QString cfg = QDir::homePath() + QStringLiteral("/.config/pdm/client.toml");
    QFile f(cfg);
    if (!f.open(QIODevice::ReadOnly | QIODevice::Text)) {
        return {};
    }
    while (!f.atEnd()) {
        const QString line = QString::fromUtf8(f.readLine()).trimmed();
        if (line.startsWith(QStringLiteral("vault_path"))) {
            const int eq = line.indexOf(QLatin1Char('='));
            if (eq < 0) {
                return {};
            }
            QString v = line.mid(eq + 1).trimmed();
            if (v.startsWith(QLatin1Char('"')) && v.endsWith(QLatin1Char('"')) && v.size() >= 2) {
                v = v.mid(1, v.size() - 2);
            }
            return v;
        }
    }
    return {};
}
} // namespace

QStringList PdmFileItemAction::selectedPaths(const KFileItemListProperties &infos) const
{
    QStringList out;
    const QString vault = readVaultRoot();
    if (vault.isEmpty()) {
        return out;
    }
    // Canonicalize both sides so symlinks (e.g. ~/CAD-Vault -> /mnt/data/CAD-Vault)
    // don't break the prefix check. Fall back to cleanPath if canonicalization fails.
    QString vaultCanon = QFileInfo(vault).canonicalFilePath();
    if (vaultCanon.isEmpty()) {
        vaultCanon = QDir::cleanPath(vault);
    }
    for (const QUrl &url : infos.urlList()) {
        QString local = QFileInfo(url.toLocalFile()).canonicalFilePath();
        if (local.isEmpty()) {
            local = QDir::cleanPath(url.toLocalFile());
        }
        if (local == vaultCanon) {
            continue; // the vault root itself has no rel path
        }
        if (local.startsWith(vaultCanon + QLatin1Char('/'))) {
            QString rel = local.mid(vaultCanon.size() + 1);
            rel.replace(QDir::separator(), QLatin1Char('/'));
            out << rel;
        }
    }
    return out;
}

QJsonObject PdmFileItemAction::ipcRequest(const QJsonObject &request, int timeoutMs) const
{
    return ipcCall(daemonSocketPath(), request, timeoutMs);
}

QList<QAction *> PdmFileItemAction::actions(const KFileItemListProperties &fileItemInfos, QWidget *parentWidget)
{
    QList<QAction *> result;
    const QStringList paths = selectedPaths(fileItemInfos);
    if (paths.isEmpty()) {
        return result;
    }

    // Ask daemon for status (short timeout; plugin must stay snappy).
    QJsonArray pathArr;
    for (const QString &p : paths) {
        pathArr.append(p);
    }
    const QJsonObject statusReq = {
        {QStringLiteral("type"), QStringLiteral("get_file_statuses")},
        {QStringLiteral("data"), QJsonObject{{QStringLiteral("paths"), pathArr}}},
    };
    const QJsonObject resp = ipcRequest(statusReq, 250);
    const QJsonArray statuses = resp.value(QStringLiteral("FileStatuses")).toArray();

    auto *lockAct = new QAction(parentWidget);
    lockAct->setIcon(QIcon::fromTheme(QStringLiteral("object-locked")));
    lockAct->setText(i18n("PDM: Lock File(s)"));
    QObject::connect(lockAct, &QAction::triggered, this, [this, paths]() {
        ipcRequest({{QStringLiteral("type"), QStringLiteral("lock_files")},
                    {QStringLiteral("data"), QJsonObject{{QStringLiteral("paths"), QJsonArray::fromStringList(paths)}}}}, 2000);
    });
    result << lockAct;

    auto *unlockAct = new QAction(parentWidget);
    unlockAct->setIcon(QIcon::fromTheme(QStringLiteral("document-save")));
    unlockAct->setText(i18n("PDM: Unlock & Sync"));
    QObject::connect(unlockAct, &QAction::triggered, this, [this, paths]() {
        ipcRequest({{QStringLiteral("type"), QStringLiteral("unlock_files")},
                    {QStringLiteral("data"), QJsonObject{
                        {QStringLiteral("paths"), QJsonArray::fromStringList(paths)},
                        {QStringLiteral("commit_if_dirty"), true}}}}, 5000);
    });
    result << unlockAct;

    auto *syncAct = new QAction(parentWidget);
    syncAct->setIcon(QIcon::fromTheme(QStringLiteral("view-refresh")));
    syncAct->setText(i18n("PDM: Sync Now"));
    QObject::connect(syncAct, &QAction::triggered, this, [this, paths]() {
        ipcRequest({{QStringLiteral("type"), QStringLiteral("sync_now")},
                    {QStringLiteral("data"), QJsonObject{{QStringLiteral("paths"), QJsonArray::fromStringList(paths)}}}}, 10000);
    });
    result << syncAct;

    // Per-file lock annotations when daemon answered.
    if (!statuses.isEmpty()) {
        for (const QJsonValue &v : statuses) {
            const QJsonObject st = v.toObject();
            const QString lockUser = st.value(QStringLiteral("locked_by_user")).toString();
            const bool lockedByMe = st.value(QStringLiteral("is_locked_by_me")).toBool();
            const QString stateStr = st.value(QStringLiteral("sync_state")).toString();
            if (!lockUser.isEmpty() && !lockedByMe) {
                auto *info = new QAction(parentWidget);
                info->setText(i18n("PDM: Locked by %1", lockUser));
                info->setEnabled(false);
                result << info;
            } else if (stateStr == QLatin1String("LOCAL_MODIFIED")) {
                auto *mod = new QAction(parentWidget);
                mod->setText(i18n("PDM: Unsynced changes"));
                mod->setEnabled(false);
                result << mod;
            }
        }
    }

    // Open in pdm-ui for history/advanced ops
    auto *uiAct = new QAction(parentWidget);
    uiAct->setIcon(QIcon::fromTheme(QStringLiteral("applications-development")));
    uiAct->setText(i18n("PDM: Open in Midnight PDM"));
    QObject::connect(uiAct, &QAction::triggered, this, []() {
        const QString ui = QStandardPaths::findExecutable(QStringLiteral("pdm-ui"));
        if (!ui.isEmpty()) {
            QProcess::startDetached(ui, {});
        }
    });
    result << uiAct;

    return result;
}

K_PLUGIN_CLASS_WITH_JSON(PdmFileItemAction, "pdmfileitemaction.json")

#include "pdmfileitemaction.moc"
