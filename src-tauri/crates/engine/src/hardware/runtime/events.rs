//! Only complete lines can establish a successful evaluation. Keep requested
//! multipliers distinct from a provider's observed presentation count.
use super::*;
use crate::hardware::adapters::has;

macro_rules! capture {
    ($line:expr,$pattern:literal) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
        RE.captures($line)
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str())
    }};
}
fn nonzero(code: &str) -> bool {
    !code
        .to_ascii_lowercase()
        .trim_start_matches("0x")
        .trim_start_matches('0')
        .is_empty()
}
fn count(s: &str) -> Value {
    s.parse::<u64>()
        .map(Value::from)
        .unwrap_or_else(|_| json!(s.parse::<f64>().ok()))
}
pub(super) fn relevant(line: &str) -> bool {
    has!(
        line,
        r"telemetry.*nr\[|NR-VERDICT|0xbad00001|not supported|unsupported GPU|Failed to load nvngx_dlssnr|NR_LAB_READBACK|initialized|CreateFeature.*18|NR runtime loaded|slDLSSGGetState|DLSS-G state sample|ForceMultiplier|requested multiplier|Effective request"
    )
}
pub(super) fn parse(events: &[Value], now: f64) -> Value {
    let (mut nr, mut mfg, mut requested) = (Value::Null, Value::Null, Value::Null);
    let mut sorted = events.iter().collect::<Vec<_>>();
    sorted.sort_by(|a, b| time(a).total_cmp(&time(b)));
    let mut evidence = VecDeque::new();
    for event in sorted {
        let s = text(&event["line"]);
        let mut note = |kind: &str, code: &str, label: &str, detail: &str, mut extra: Value| {
            extra["at"] = event["at"].clone();
            extra["source"] = event["file"].clone();
            extra["evidence"] = s.chars().take(700).collect::<String>().into();
            let mut v = state_with(code, label, detail, extra);
            if kind == "nr" {
                nr = v.clone();
            } else {
                mfg = v.clone();
            }
            v["feature"] = kind.into();
            if evidence.len() == 12 {
                evidence.pop_front();
            }
            evidence.push_back(v);
        };
        if let Some(n) = capture!(s, r"(?i)telemetry(?-u:\b).*(?-u:\b)nr\[evals=([0-9]+)") {
            let active = nonzero(n);
            note(
                "nr",
                if active { "active" } else { "idle" },
                if active {
                    "正在执行神经渲染"
                } else {
                    "当前采样未执行"
                },
                &format!("本次遥测窗口成功执行 {n} 帧。"),
                json!({"evaluatedFrames":count(n)}),
            );
        } else if capture!(s, r"(NR-VERDICT)(?-u:\b)").is_some() {
            if let Some(code) = capture!(s, r"(?-u:\b)state=([A-Z_]+)") {
                if code == "ENGAGED" {
                    note(
                        "nr",
                        "observed",
                        "本次运行已生效",
                        "插件报告 ENGAGED；当前是否持续执行，以新的成功帧遥测为准。",
                        json!({}),
                    );
                } else {
                    let off = code.contains("OFF") || code.contains("DISABLED");
                    note(
                        "nr",
                        if off { "off" } else { "idle" },
                        if off {
                            "神经渲染已关闭"
                        } else {
                            "尚未进入神经渲染"
                        },
                        &format!("插件状态：{code}。"),
                        json!({}),
                    );
                }
            }
        } else if has!(
            s,
            r"(?:DLSSNR|DLSS5|Neural|feature\s*18|NR).*?(?:0xbad00001|not supported|unsupported GPU)|Failed to load nvngx_dlssnr"
        ) {
            note(
                "nr",
                "error",
                "神经渲染加载失败",
                if has!(s, r"0xbad00001") {
                    "NGX 返回 0xBAD00001：GPU 或提供程序不受支持。"
                } else {
                    "插件报告神经运行库不支持或加载失败。"
                },
                json!({}),
            );
        } else if capture!(
            s,
            r"(NR_LAB_READBACK Enable DLSS Neural Rendering=0(?:\.0+)?)(?-u:\b)"
        )
        .is_some()
        {
            note(
                "nr",
                "off",
                "神经渲染已关闭",
                "原始插件回读的开关为关闭。",
                json!({}),
            );
        } else if has!(
            s,
            r"DLSSNR.*initialized|CreateFeature.*18.*succeeded|NR runtime loaded"
        ) {
            note(
                "nr",
                "initialized",
                "神经运行库已初始化",
                "尚未收到成功执行帧的证据。",
                json!({}),
            );
        }
        if let Some(n) = capture!(
            s,
            r"(?i)mfgunlock: slDLSSGGetState reports\s+([0-9]+)\s+frame"
        )
        .or_else(|| {
            capture!(
                s,
                r"(?i)DLSS-G state sample: frames presented since prior query=([0-9]+)"
            )
        }) {
            if capture!(s, r"(?i)(?-u:\b)status\s*=\s*(0x[0-9a-f]+|[0-9]+)(?-u:\b)")
                .is_some_and(nonzero)
            {
                note(
                    "mfg",
                    "error",
                    "帧生成报告错误",
                    "该呈现采样同时带有非零运行状态。",
                    json!({}),
                );
            } else {
                let active = n.parse::<f64>().is_ok_and(|v| v >= 2.0);
                let label = if active {
                    format!("提供程序已呈现 {n} 帧")
                } else {
                    "当前未观察到补帧".into()
                };
                note(
                    "mfg",
                    if active { "active" } else { "idle" },
                    &label,
                    &format!(
                        "DLSS-G 在两次状态查询之间报告 {n} 帧；这不是显示器实测帧率，也不单独证明固定倍率。"
                    ),
                    json!({"providerPresentations":count(n)}),
                );
            }
        }
        if capture!(
            s,
            r"(?i)mfgunlock: slDLSSGGetState runtime status is (0x[0-9a-f]+)(?-u:\b)"
        )
        .is_some_and(nonzero)
        {
            note(
                "mfg",
                "error",
                "帧生成报告错误",
                "DLSS-G 返回非零运行状态，请查看原始证据。",
                json!({}),
            );
        }
        if let Some(n) = capture!(
            s,
            r"(?i)(?:ForceMultiplier|requested multiplier|Effective request)\s*[:=]\s*([0-9]+)x?"
        ) {
            requested = count(n);
        }
    }
    for observation in [&mut nr, &mut mfg] {
        if observation.is_object() && now - time(observation) > FRESH {
            observation["lastState"] = observation["state"].clone();
            observation["state"] = "stale".into();
            observation["label"] = "本次记录已过期".into();
            observation["detail"] =
                "插件有本次启动的记录，但超过 30 秒没有新状态；不能据此确认当前仍在生效。".into();
        }
    }
    json!({"nr":nr,"mfg":mfg,"requested":requested,"evidence":evidence})
}
