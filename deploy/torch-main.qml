import QtQuick
import QtQuick.Layouts
import org.kde.plasma.plasmoid
import org.kde.plasma.core as PlasmaCore
import org.kde.plasma.components as PlasmaComponents
import org.kde.plasma.plasma5support as Plasma5Support
import org.kde.kirigami as Kirigami

PlasmoidItem {
    id: root
    property bool available: true
    property bool torchOn: false
    property int torchLevel: 0
    property int torchMax: 204
    property bool updatingFromRead: false

    Plasmoid.status: root.available ? PlasmaCore.Types.ActiveStatus : PlasmaCore.Types.HiddenStatus
    Plasmoid.icon: torchOn ? "flashlight-on" : "flashlight-off"
    toolTipMainText: "后置手电筒"
    toolTipSubText: torchOn ? ("已开启 · " + Math.round(torchLevel * 100 / torchMax) + "%") : "已关闭"

    Plasma5Support.DataSource {
        id: exec
        engine: "executable"
        connectedSources: []
        onNewData: function(source, data) {
            var stdout = (data["stdout"] || "").trim()
            if (stdout.length > 0) {
                try {
                    var obj = JSON.parse(stdout)
                    root.updatingFromRead = true
                    if (obj.available !== undefined) root.available = !!obj.available
                    root.torchOn = !!obj.on
                    root.torchLevel = obj.level || 0
                    root.torchMax = obj.max || 204
                    root.updatingFromRead = false
                } catch (e) {
                    root.updatingFromRead = false
                }
            }
            disconnectSource(source)
        }
    }

    function runCmd(cmd) {
        exec.connectSource(cmd)
    }

    function setPreset(frac) {
        var val = Math.round(frac * root.torchMax)
        root.runCmd("/home/lxt/.local/bin/erhai-kded ctl torch set-now " + val)
    }

    Component.onCompleted: root.runCmd("/home/lxt/.local/bin/erhai-kded ctl torch status")
    onExpandedChanged: {
        if (expanded) {
            root.runCmd("/home/lxt/.local/bin/erhai-kded ctl torch status")
        }
    }

    compactRepresentation: MouseArea {
        acceptedButtons: Qt.LeftButton | Qt.MiddleButton
        onClicked: function(mouse) {
            if (mouse.button === Qt.MiddleButton) {
                root.runCmd("/home/lxt/.local/bin/erhai-kded ctl torch toggle")
            } else {
                root.expanded = !root.expanded
            }
        }
        Kirigami.Icon {
            anchors.fill: parent
            source: root.torchOn ? "flashlight-on" : "flashlight-off"
            active: parent.containsMouse
        }
    }

    fullRepresentation: ColumnLayout {
        Layout.preferredWidth: Kirigami.Units.gridUnit * 16
        Layout.minimumWidth: Kirigami.Units.gridUnit * 15
        spacing: Kirigami.Units.smallSpacing

        RowLayout {
            Layout.fillWidth: true
            PlasmaComponents.Label {
                text: "后置手电筒"
                font.bold: true
                Layout.fillWidth: true
            }
            PlasmaComponents.Switch {
                checked: root.torchOn
                onToggled: root.runCmd("/home/lxt/.local/bin/erhai-kded ctl torch toggle")
            }
        }

        RowLayout {
            Layout.fillWidth: true
            PlasmaComponents.Slider {
                id: slider
                Layout.fillWidth: true
                from: 0
                to: root.torchMax
                stepSize: 4
                value: root.torchLevel
                onMoved: {
                    if (!root.updatingFromRead) {
                        root.runCmd("/home/lxt/.local/bin/erhai-kded ctl torch set " + Math.round(value))
                    }
                }
            }
            PlasmaComponents.Label {
                text: Math.round(slider.value * 100 / root.torchMax) + "%"
                Layout.minimumWidth: Kirigami.Units.gridUnit * 2.5
                horizontalAlignment: Text.AlignRight
            }
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            PlasmaComponents.Button { text: "最高"; Layout.fillWidth: true; onClicked: root.setPreset(1.00) }
            PlasmaComponents.Button { text: "高";   Layout.fillWidth: true; onClicked: root.setPreset(0.75) }
            PlasmaComponents.Button { text: "中";   Layout.fillWidth: true; onClicked: root.setPreset(0.40) }
            PlasmaComponents.Button { text: "低";   Layout.fillWidth: true; onClicked: root.setPreset(0.15) }
            PlasmaComponents.Button { text: "关";   Layout.fillWidth: true; onClicked: root.setPreset(0.00) }
        }
    }
}
