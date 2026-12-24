import QtQuick
import QtQuick.Layouts
import org.kde.plasma.plasmoid
import org.kde.plasma.core as PlasmaCore
import org.kde.plasma.components as PlasmaComponents
import org.kde.plasma.plasma5support as Plasma5Support
import org.kde.kirigami as Kirigami

PlasmoidItem {
    id: root
    property bool visibleInPanel: true
    property bool showOnBattery: true
    property bool online: false
    property double powerW: 0.0
    property double voltageV: 0.0
    property double tempC: 0.0
    property int capacity: 0
    property string statusText: "Unknown"
    property bool inhibitSupported: false
    property bool inhibited: false
    property string inputText: "—"
    property string cellsText: "—"
    property string tempText: "—"
    property string etaText: "—"
    property string pathText: "电池供电"
    property string requestText: "—"
    property string exitsText: "—"
    property string reasonText: "—"
    property bool hasAwake: false
    property string awakeText: "—"
    property bool syncingSwitches: false

    preferredRepresentation: compactRepresentation
    Plasmoid.status: root.visibleInPanel ? PlasmaCore.Types.ActiveStatus : PlasmaCore.Types.HiddenStatus

    function fmtNum(v, digits, unit) {
        if (v === null || v === undefined || !isFinite(v)) return "—"
        return Number(v).toFixed(digits) + " " + unit
    }

    function fmtEta(mins) {
        if (mins === null || mins === undefined || !isFinite(mins) || mins <= 0) return "—"
        var m = Math.round(mins)
        if (m <= 60) return m + " 分钟"
        return Math.floor(m / 60) + " 小时 " + (m % 60) + " 分钟"
    }

    function joinParts(arr) {
        var out = []
        for (var i = 0; i < arr.length; i++) {
            if (arr[i] && arr[i] !== "—") out.push(arr[i])
        }
        return out.length > 0 ? out.join(" · ") : "—"
    }

    function applyStatus(stdout) {
        var s = (stdout || "").trim()
        if (s.length === 0) return
        try {
            var o = JSON.parse(s)
            if (o.error) return
            root.syncingSwitches = true
            root.visibleInPanel = !!o.visible_in_panel
            root.showOnBattery = !!o.show_on_battery
            root.online = !!o.online
            root.powerW = o.power_w || 0.0
            root.voltageV = o.voltage_v || 0.0
            root.tempC = o.temp_c || 0.0
            root.capacity = o.capacity || 0
            root.statusText = o.status || "Unknown"
            root.inhibitSupported = !!o.inhibit_supported
            root.inhibited = !!o.inhibited

            root.inputText = o.online
                ? joinParts([fmtNum(o.input_v, 1, "V"), fmtNum(o.input_a, 2, "A"), fmtNum(o.input_w, 1, "W")])
                : "—"

            if (o.cells && o.cells.length > 0) {
                var vs = [], ts = []
                for (var i = 0; i < o.cells.length; i++) {
                    vs.push(fmtNum(o.cells[i].volts, 2, "V"))
                    ts.push(fmtNum(o.cells[i].temp_c, 1, "°C"))
                }
                root.cellsText = vs.join(" / ")
                root.tempText = ts.join(" / ")
            } else {
                root.cellsText = fmtNum(o.voltage_v, 2, "V")
                root.tempText = fmtNum(o.temp_c, 1, "°C")
            }

            root.etaText = fmtEta(o.eta_min)
            root.pathText = o.online ? (o.path || "—") : "电池供电"
            root.requestText = o.online
                ? joinParts([fmtNum(o.request_v, 2, "V"), fmtNum(o.request_a, 2, "A")])
                : "—"
            root.exitsText = (o.online && o.exits !== null && o.exits !== undefined) ? String(o.exits) : "—"
            root.reasonText = (o.online && o.reason_text) ? o.reason_text : "—"
            root.hasAwake = (o.awake !== null && o.awake !== undefined)
            root.awakeText = root.hasAwake ? (o.awake ? "是" : "否") : "—"
            root.syncingSwitches = false
        } catch (e) {
            root.syncingSwitches = false
        }
    }

    // Native C++ QTimer reading <0.5ms RAM cache from erhai-kded (zero Python, zero PMIC GLINK when cached/screen off)
    Plasma5Support.DataSource {
        id: pollExec
        engine: "executable"
        interval: root.online ? 2500 : 10000
        connectedSources: ["/home/lxt/.local/bin/erhai-kded ctl charge"]
        onNewData: function(source, data) {
            root.applyStatus(data["stdout"])
        }
    }

    Plasma5Support.DataSource {
        id: actionExec
        engine: "executable"
        connectedSources: []
        onNewData: function(source, data) {
            if (source.indexOf("erhai-kded ctl charge") !== -1) {
                root.applyStatus(data["stdout"])
            } else if (source.indexOf("tablet-charge-behaviour") !== -1) {
                actionExec.connectSource("/home/lxt/.local/bin/erhai-kded ctl charge --refresh")
            }
            disconnectSource(source)
        }
    }

    onExpandedChanged: {
        if (expanded) {
            actionExec.connectSource("/home/lxt/.local/bin/erhai-kded ctl charge --refresh")
        }
    }

    compactRepresentation: MouseArea {
        visible: root.visibleInPanel
        Layout.minimumWidth: root.visibleInPanel ? (lbl.implicitWidth + Kirigami.Units.smallSpacing * 2) : 0
        Layout.preferredWidth: root.visibleInPanel ? (lbl.implicitWidth + Kirigami.Units.smallSpacing * 2) : 0
        onClicked: root.expanded = !root.expanded
        PlasmaComponents.Label {
            id: lbl
            anchors.centerIn: parent
            property bool discharging: root.powerW < 0
            text: root.online
                ? ("⚡ " + root.powerW.toFixed(1) + "W" + (root.pathText && root.pathText !== "—" ? (" · " + root.pathText) : ""))
                : ((discharging ? "↘ " : "") + root.powerW.toFixed(1) + "W")
            color: discharging ? "#ffbe6f" : Kirigami.Theme.textColor
            font.pixelSize: Kirigami.Theme.smallFont.pixelSize
        }
    }

    fullRepresentation: ColumnLayout {
        Layout.preferredWidth: Kirigami.Units.gridUnit * 19
        Layout.minimumWidth: Kirigami.Units.gridUnit * 17
        spacing: Kirigami.Units.smallSpacing

        PlasmaComponents.Label {
            text: "电池与快充诊断 (" + root.capacity + "% · " + root.statusText + ")"
            font.bold: true
        }

        GridLayout {
            Layout.fillWidth: true
            columns: 2
            rowSpacing: 2
            columnSpacing: Kirigami.Units.largeSpacing

            PlasmaComponents.Label { text: "充电器输入"; opacity: 0.75 }
            PlasmaComponents.Label { text: root.inputText; Layout.fillWidth: true; horizontalAlignment: Text.AlignRight }

            PlasmaComponents.Label { text: "电池净功率"; opacity: 0.75 }
            PlasmaComponents.Label { text: (root.powerW >= 0 ? "+" : "") + root.powerW.toFixed(2) + " W"; Layout.fillWidth: true; horizontalAlignment: Text.AlignRight }

            PlasmaComponents.Label { text: "电芯电压"; opacity: 0.75 }
            PlasmaComponents.Label { text: root.cellsText; Layout.fillWidth: true; horizontalAlignment: Text.AlignRight }

            PlasmaComponents.Label { text: "电池温度"; opacity: 0.75 }
            PlasmaComponents.Label { text: root.tempText; Layout.fillWidth: true; horizontalAlignment: Text.AlignRight }

            PlasmaComponents.Label { text: "按当前功率充满"; opacity: 0.75 }
            PlasmaComponents.Label { text: root.etaText; Layout.fillWidth: true; horizontalAlignment: Text.AlignRight }

            PlasmaComponents.Label { text: "充电通路"; opacity: 0.75 }
            PlasmaComponents.Label { text: root.pathText; Layout.fillWidth: true; horizontalAlignment: Text.AlignRight }

            PlasmaComponents.Label { text: "请求电压和电流"; opacity: 0.75 }
            PlasmaComponents.Label { text: root.requestText; Layout.fillWidth: true; horizontalAlignment: Text.AlignRight }

            PlasmaComponents.Label { text: "本次快充退出"; opacity: 0.75 }
            PlasmaComponents.Label { text: root.exitsText; Layout.fillWidth: true; horizontalAlignment: Text.AlignRight }

            PlasmaComponents.Label { text: "上次退出原因"; opacity: 0.75; Layout.alignment: Qt.AlignTop }
            PlasmaComponents.Label { text: root.reasonText; Layout.fillWidth: true; horizontalAlignment: Text.AlignRight; wrapMode: Text.WordWrap }

            PlasmaComponents.Label { text: "保持唤醒以继续快充"; opacity: 0.75; visible: root.hasAwake }
            PlasmaComponents.Label { text: root.awakeText; Layout.fillWidth: true; horizontalAlignment: Text.AlignRight; visible: root.hasAwake }
        }

        Kirigami.Separator { Layout.fillWidth: true }

        RowLayout {
            Layout.fillWidth: true
            PlasmaComponents.Label {
                text: "拔线后显示放电功率"
                Layout.fillWidth: true
            }
            PlasmaComponents.Switch {
                checked: root.showOnBattery
                onToggled: {
                    if (!root.syncingSwitches) {
                        actionExec.connectSource("/home/lxt/.local/bin/erhai-kded ctl charge --show-on-battery " + (checked ? "true" : "false"))
                    }
                }
            }
        }

        RowLayout {
            Layout.fillWidth: true
            visible: root.inhibitSupported
            PlasmaComponents.Label {
                text: "暂停电池充电"
                Layout.fillWidth: true
            }
            PlasmaComponents.Switch {
                checked: root.inhibited
                onToggled: {
                    if (!root.syncingSwitches) {
                        var arg = checked ? "inhibit-charge" : "auto"
                        actionExec.connectSource("pkexec /usr/libexec/tablet-charge-behaviour " + arg)
                    }
                }
            }
        }
    }
}
