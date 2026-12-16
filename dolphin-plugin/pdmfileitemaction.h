/*
 * Midnight PDM — KDE Dolphin context-menu plugin.
 *
 * KAbstractFileItemActionPlugin that talks to pdm-daemon over its unix
 * domain socket ($XDG_RUNTIME_DIR/pdm-daemon-<user>.sock) using the same
 * length-prefixed JSON protocol as pdm-ui/pdm-cli.
 */

#pragma once

#include <KAbstractFileItemActionPlugin>
#include <KPluginMetaData>

class PdmFileItemAction : public KAbstractFileItemActionPlugin
{
    Q_OBJECT
public:
    explicit PdmFileItemAction(QObject *parent, const KPluginMetaData &metaData, const QVariantList &args);
    ~PdmFileItemAction() override;

    QList<QAction *> actions(const KFileItemListProperties &fileItemInfos, QWidget *parentWidget) override;

private:
    /// Send one IPC request, return parsed JSON response object (empty on error).
    QJsonObject ipcRequest(const QJsonObject &request, int timeoutMs = 400) const;
    QStringList selectedPaths(const KFileItemListProperties &infos) const;
    QString daemonSocketPath() const;
};
