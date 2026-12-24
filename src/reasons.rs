// SPDX-License-Identifier: MIT
// Port of upstream charge-indicator@tablet-linux/reasons.js

struct ReasonEntry {
    keys: &'static [&'static str],
    en: &'static str,
    zh: &'static str,
}

const REASONS: &[ReasonEntry] = &[
    ReasonEntry {
        keys: &["phy-arm-failed"],
        en: "The charging link could not start.",
        zh: "未能启动充电通信。",
    },
    ReasonEntry {
        keys: &["pump-stop-pending"],
        en: "The charge pumps could not confirm shutdown.",
        zh: "未能确认电荷泵已关闭。",
    },
    ReasonEntry {
        keys: &["retry-exhausted"],
        en: "The charger could not resume after repeated handshakes.",
        zh: "多次重新握手后，充电器仍未恢复快充。",
    },
    ReasonEntry {
        keys: &["no-vooc-response"],
        en: "The charger did not respond to the handshake.",
        zh: "充电器未回应握手请求。",
    },
    ReasonEntry {
        keys: &["unsupported-model"],
        en: "The charger model is unsupported for SUPERVOOC.",
        zh: "当前充电器型号不支持这条 SUPERVOOC 通路。",
    },
    ReasonEntry {
        keys: &["outside-cell-curve"],
        en: "The cell is outside its SUPERVOOC charging range.",
        zh: "电芯状态超出 SUPERVOOC 充电范围。",
    },
    ReasonEntry {
        keys: &["adc-limit-or-io"],
        en: "A pump reading exceeded its limit or its protection status could not be read.",
        zh: "电荷泵读数超限，或无法读取保护状态。",
    },
    ReasonEntry {
        keys: &["buck-tail"],
        en: "Charging switched to the buck charger to finish topping up.",
        zh: "已转入普通充电，继续完成尾段补电。",
    },
    ReasonEntry {
        keys: &["cell-envelope-or-adc"],
        en: "Cell conditions or sensor readings prevented further fast charging.",
        zh: "电芯状态或传感器读数无法满足继续快充的条件。",
    },
    ReasonEntry {
        keys: &["pump-status-io"],
        en: "The charge pump status could not be read.",
        zh: "无法读取电荷泵状态。",
    },
    ReasonEntry {
        keys: &["ucp-restore-io"],
        en: "The charge pump could not restore low-current protection.",
        zh: "电荷泵未能恢复欠流保护。",
    },
    ReasonEntry {
        keys: &["route-released"],
        en: "The controller released the SUPERVOOC charging path.",
        zh: "充电控制器已释放 SUPERVOOC 通路。",
    },
    ReasonEntry {
        keys: &["adapter-reported-bad-connection"],
        en: "The charger reported a poor connection.",
        zh: "充电器报告连接不良。",
    },
    ReasonEntry {
        keys: &["detach", "detached", "physical disconnect", "charger removed"],
        en: "The charger was disconnected.",
        zh: "充电器已断开。",
    },
    ReasonEntry {
        keys: &["not-a-pps-adapter", "no usable PPS APDO"],
        en: "The charger has no usable PPS profile.",
        zh: "充电器没有可用的 PPS 档位。",
    },
    ReasonEntry {
        keys: &["serial-vooc-engaged", "protocol upgrade", "PPS handover", "source protocol changed"],
        en: "Charging switched to another protocol.",
        zh: "已切换到另一种充电协议。",
    },
    ReasonEntry {
        keys: &["vbat-cv", "battery voltage reached", "cell taper complete"],
        en: "The cell reached its target voltage.",
        zh: "电芯已达到目标电压。",
    },
    ReasonEntry {
        keys: &["vbat-low"],
        en: "Cell voltage is too low for fast charging.",
        zh: "电芯电压低于快充范围。",
    },
    ReasonEntry {
        keys: &["temp-out-of-window", "battery temperature"],
        en: "Battery temperature is outside the fast-charge range.",
        zh: "电池温度超出快充范围。",
    },
    ReasonEntry {
        keys: &["vbus-collapse", "vbus-not-rising", "contract-not-reached", "QC failed to reach opening voltage"],
        en: "The charger could not sustain the requested voltage.",
        zh: "充电器未能维持请求的电压。",
    },
    ReasonEntry {
        keys: &["contract-lost", "PD reset"],
        en: "The charger lost the negotiated voltage.",
        zh: "充电器退出了协商电压档。",
    },
    ReasonEntry {
        keys: &["pack-stall", "no current", "bus current too low", "opening current unavailable"],
        en: "Too little current reached the battery.",
        zh: "充电电流不足，已退出快充。",
    },
    ReasonEntry {
        keys: &[
            "request refused",
            "request-refused",
            "request failed",
            "prop-set-failed",
            "start refused",
            "stage refused",
            "buck charger refused",
            "UFCS initial request",
        ],
        en: "The charging request was refused.",
        zh: "充电请求未获接受。",
    },
    ReasonEntry {
        keys: &["source capabilities changed", "source capabilities", "qualified protocol retry"],
        en: "The charger is renegotiating its output.",
        zh: "充电器正在重新协商输出。",
    },
    ReasonEntry {
        keys: &["battery limit", "battery protection"],
        en: "Battery protection limited charging.",
        zh: "电池保护限制了充电。",
    },
    ReasonEntry {
        keys: &["battery current too high", "cell current too high", "sustained battery overcurrent"],
        en: "Battery current exceeded its limit.",
        zh: "电池电流超过保护上限。",
    },
    ReasonEntry {
        keys: &[
            "bus current too high",
            "bus voltage too high",
            "VBUS outside limits",
            "SC8547A OVP/OCP",
            "hw-ovp-ocp",
        ],
        en: "Input voltage or current exceeded the charging range.",
        zh: "输入电压或电流超出充电范围。",
    },
    ReasonEntry {
        keys: &["pump not ready", "pump unavailable", "stage turned itself off"],
        en: "The charge pump is unavailable.",
        zh: "电荷泵未能继续工作。",
    },
    ReasonEntry {
        keys: &["stage temperature"],
        en: "The charge pump reached its temperature limit.",
        zh: "电荷泵已达到温度上限。",
    },
    ReasonEntry {
        keys: &[
            "gauge unavailable",
            "gauge-unavailable",
            "stage read failed",
            "read failed",
            "pack temperature unavailable",
            "charger type read failed",
            "telemetry read failed",
            "VBUS read failed",
        ],
        en: "A charging measurement is unavailable.",
        zh: "无法读取充电所需的测量值。",
    },
    ReasonEntry {
        keys: &["adapter authentication", "authentication read failed", "high current authorization inactive"],
        en: "High-current charging authorization is unavailable.",
        zh: "充电器未能维持大电流认证。",
    },
    ReasonEntry {
        keys: &["profile float voltage not confirmed", "float voltage not confirmed"],
        en: "The target cell voltage was not confirmed.",
        zh: "未能确认电芯目标电压。",
    },
    ReasonEntry {
        keys: &["source voltage range exhausted", "no high-voltage sink"],
        en: "No suitable high-voltage profile is available.",
        zh: "没有可用的高压充电档位。",
    },
    ReasonEntry {
        keys: &["unknown source", "UFCS source unavailable"],
        en: "The charger is no longer recognized.",
        zh: "无法识别当前充电器。",
    },
    ReasonEntry {
        keys: &["system sleep", "suspend timeout"],
        en: "Charging changed as the tablet entered sleep.",
        zh: "平板进入睡眠时切换了充电状态。",
    },
    ReasonEntry {
        keys: &["pump watchdog deadline missed"],
        en: "The charge pump timed out.",
        zh: "电荷泵响应超时。",
    },
    ReasonEntry {
        keys: &["policy disabled", "policy stop", "disabled", "forced"],
        en: "The charging controller ended fast charging.",
        zh: "充电控制器已结束快充。",
    },
    ReasonEntry {
        keys: &["source, policy or battery unavailable", "buck FCC unavailable"],
        en: "Charging conditions could not be confirmed.",
        zh: "无法确认继续快充所需的条件。",
    },
    ReasonEntry {
        keys: &["cleanup retry", "pending stop", "pending restore"],
        en: "The controller is returning to normal charging.",
        zh: "充电控制器正在恢复普通充电。",
    },
    ReasonEntry {
        keys: &["ADSP restart", "driver stopped", "unbind"],
        en: "The charging controller stopped.",
        zh: "充电控制器已停止。",
    },
    ReasonEntry {
        keys: &["USB source role"],
        en: "The tablet switched to supplying power.",
        zh: "平板已切换为对外供电。",
    },
];

pub fn translate_reason(key: &str, chinese: bool) -> String {
    for entry in REASONS {
        if entry.keys.contains(&key) {
            return if chinese { entry.zh } else { entry.en }.to_string();
        }
    }
    key.to_string()
}
