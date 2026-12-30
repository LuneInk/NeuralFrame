//! Interpret the live MFG protocol. A request does not imply output.
//! Preserve the full decimal process birth before JSON numbers lose precision.
use super::*;
use crate::hardware::telemetry::{display, number, truthy};
use crate::storage::wuwa;

fn nonzero(v: &Value) -> Value {
    json!(number(v).filter(|n| *n != 0.0))
}
fn safe_integer(v: &Value) -> Option<i64> {
    v.as_f64()
        .filter(|n| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0)
        .map(|n| n as i64)
}
fn string_value(s: &Value, key: &str) -> String {
    display(s.get(key))
}
fn copy(output: &mut Value, dest: &str, data: &Value, key: &str) {
    if let Some(value) = data.get(key) {
        output[dest] = value.clone();
    }
}

pub(super) fn status(log: &Value, proc: &Value, now: f64) -> Option<Value> {
    static BIRTH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""processBirth"\s*:\s*"?([0-9]+)"#).unwrap());
    let start = milliseconds(&proc["startedAt"])?;
    let modified = log["mtime"].as_f64()?;
    if log["size"].as_u64().is_some_and(|v| v > MAX_LOG)
        || modified < start
        || now - modified > FRESH
        || modified > now + 2000.0
    {
        return None;
    }
    let raw = log["text"].as_str()?;
    let data: Value = serde_json::from_str(raw).ok()?;
    if number(&data["pid"])? != proc["pid"].as_f64()? {
        return None;
    }
    if let Some(birth) = BIRTH.captures(raw)
        && !text(&proc["processBirth"]).is_empty()
        && proc["processBirth"] != birth[1]
    {
        return None;
    }
    Some(data)
}

pub(super) fn mfg(s: &Value, log: &Value, proc: &Value, now: f64) -> Value {
    let requested = nonzero(&s["multiplier"]);
    let mut extra = json!({"at":log["mtime"],"source":log["file"],"requestedMultiplier":requested,"appliedMultiplier":nonzero(&s["appliedMultiplier"]),
        "pending":s["pending"]==true,"dynamicSupported":(s["dynamicMfgSupportKnown"]==true).then_some(s["dynamicMfgSupported"]==true),
        "evidence":(["pid","getStateResult","dlssgStatus","actualFramesPresented","stateSampleAgeMs"].map(|k|format!("{}={}",if k=="pid"{"PID"}else{k},string_value(s,k))).join("; "))});
    if truthy(&s["followGame"]) {
        extra["requestedMode"] = "follow".into();
    } else {
        copy(&mut extra, "requestedMode", s, "mode");
    }
    copy(&mut extra, "appliedMode", s, "appliedMode");
    let limited = safe_integer(&s["gpuFamily"]) == Some(1)
        && safe_integer(&s["activeProviderVersionMajor"]) == Some(310)
        && matches!(safe_integer(&s["activeProviderVersionMinor"]), Some(1..=6))
        && safe_integer(&s["activeProviderVersionBuild"]).is_some_and(|v| v >= 0)
        && safe_integer(&s["safeMaximumMultiplier"]) == Some(2)
        && s["requestedMultiplierLimited"] == true
        && s["mode"] == "fixed"
        && !truthy(&s["followGame"])
        && requested.as_f64().is_some_and(|v| v > 2.0);
    let limit = |extra| {
        state_with(
            "limited",
            "当前 DLSS-G 运行库上限为 2×",
            &format!(
                "RTX 40 使用 DLSS-G 310.{}.{} 时，独立加载器最多支持 2×。已请求 {}×，重启并继续使用该运行库仍受此限制。",
                string_value(s, "activeProviderVersionMinor"),
                string_value(s, "activeProviderVersionBuild"),
                requested.as_f64().unwrap_or_default()
            ),
            extra,
        )
    };
    if !limited && (truthy(&s["restartRequired"]) || truthy(&s["streamlineRebuildRequired"])) {
        return state_with(
            "restart",
            "需要重启游戏",
            "插件明确报告重建或重启请求。",
            extra,
        );
    }
    let success = s["getStateResult"].as_f64() == Some(0.) && s["dlssgStatus"].as_f64() == Some(0.);
    if truthy(&s["getStateSeen"]) && !success {
        return state_with(
            "error",
            "帧生成报告错误",
            "DLSS-G 状态调用或运行状态返回错误。",
            extra,
        );
    }
    if s["applied"] == true && s["appliedFrameGenerationOn"] == false {
        return state_with(
            "off",
            "帧生成已关闭",
            "插件确认当前应用的帧生成开关为关闭。",
            extra,
        );
    }
    let sample = |field: &str| -> Option<f64> {
        let age = s[field].as_f64().filter(|n| *n >= 0.0)?;
        let at = log["mtime"].as_f64()? - age;
        (now - at <= FRESH && at >= milliseconds(&proc["startedAt"])? - 2000.0).then_some(at)
    };
    if s["getStateSeen"] == true
        && success
        && let Some(at) = sample("stateSampleAgeMs")
        && let Some(count) = safe_integer(&s["actualFramesPresented"]).filter(|v| *v >= 0)
    {
        extra["at"] = json!(at);
        extra["providerPresentations"] = count.into();
        if let Some(fps_at) = sample("fpsSampleAgeMs")
            && number(&s["fpsSampleWindowMs"]).is_some_and(|v| v > 0.0)
            && let Some(real) = s["realFpsMilli"].as_f64().filter(|v| *v >= 0.0)
            && let Some(output) = s["dlssFpsMilli"].as_f64().filter(|v| *v >= 0.0)
        {
            extra["fpsAt"] = json!(fps_at);
            extra["sourceFps"] = json!(real / 1000.0);
            extra["reportedOutputFps"] = json!(output / 1000.0);
        }
        if limited {
            return limit(extra);
        }
        let label = if count >= 2 {
            format!("帧生成生效 · 提供程序 {count} 帧")
        } else {
            "当前未观察到补帧".into()
        };
        let mode = if s["appliedMode"] == "dynamic" {
            "已应用动态补帧".to_owned()
        } else {
            format!(
                "已应用请求 {}×",
                if !truthy(&s["appliedMultiplier"]) {
                    "—".to_owned()
                } else {
                    string_value(s, "appliedMultiplier")
                }
            )
        };
        let pending = if truthy(&s["pending"]) {
            "，新请求仍在等待应用"
        } else {
            ""
        };
        return state_with(
            if count >= 2 { "active" } else { "idle" },
            &label,
            &format!("{mode}；提供程序呈现 {count} 帧{pending}。"),
            extra,
        );
    }
    if limited {
        limit(extra)
    } else {
        state_with(
            "waiting",
            "插件在线，等待输出采样",
            "已读到当前游戏的状态文件；尚无新鲜、成功的 DLSS-G 输出状态。",
            extra,
        )
    }
}

fn version(s: &Value, prefix: &str) -> Option<String> {
    let parts = ["Major", "Minor", "Build", "Private"]
        .map(|part| safe_integer(&s[format!("{prefix}Version{part}")]).filter(|v| *v >= 0));
    let parts = parts.into_iter().collect::<Option<Vec<_>>>()?;
    parts.iter().any(|&n| n > 0).then(|| {
        parts
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(".")
    })
}
fn standalone_state(
    s: &Value,
    now: f64,
    progress: Option<f64>,
    count: i64,
    code: i64,
    live: bool,
) -> (&'static str, &'static str, String) {
    const WAIT: &str = "已读到本次进程的状态；开关和累计次数不能证明当前持续执行。";
    if s["dlss5"] == false || code == 0 {
        return ("off", "神经渲染已关闭", WAIT.into());
    }
    if (3..=10).contains(&code) {
        let label = [
            "神经模型未找到",
            "模型或显卡不受支持",
            "需要更新显卡驱动",
            "神经渲染初始化失败",
            "神经渲染执行失败",
            "另一组件正在接管神经渲染",
            "缺少深度或运动矢量等输入",
            "当前执行时机不受支持",
        ][(code - 3) as usize];
        let result = if s["dlss5Result"].is_null() {
            "未知".into()
        } else {
            string_value(s, "dlss5Result")
        };
        return (
            "error",
            label,
            format!("组件状态 {code}；返回码 {result}。"),
        );
    }
    if s["dlss5Pending"] == true {
        return (
            "pending",
            "参数等待应用",
            "组件正在等待 GPU 工作完成，回读参数尚不能作为实际生效参数。".into(),
        );
    }
    if code == 2 && live && count > 0 {
        return if progress.is_some_and(|p| p != 0.0 && now - p <= FRESH) {
            (
                "active",
                "正在执行神经渲染",
                format!("已观察到执行计数增长；本次累计 {count} 次。"),
            )
        } else {
            (
                "observed",
                "本次运行执行过，等待连续采样",
                format!("本次累计 {count} 次；需连续采样确认是否仍在执行。"),
            )
        };
    }
    ("waiting", "等待游戏执行神经渲染", WAIT.into())
}
pub(super) fn standalone(s: &Value, log: &Value, now: f64, previous: &Value) -> Option<Value> {
    static DEFAULTS: LazyLock<Value> = LazyLock::new(|| wuwa::neural_settings("rtx40_laptop"));
    let count = safe_integer(&s["dlss5Evaluations"])?;
    let code = safe_integer(&s["dlss5State"])?;
    let at = log["mtime"].as_f64()?;
    let live = number(&s["dlss5Live"]).is_some_and(|n| n > 0.0);
    let ready = s["dlss5"] != false && code == 2 && live && s["dlss5Pending"] != true;
    let progress = if !ready {
        None
    } else if let Some((old_at, old_count)) = previous["at"]
        .as_f64()
        .zip(safe_integer(&previous["count"]))
    {
        if at > old_at && count > old_count {
            Some(at)
        } else if at >= old_at && count >= old_count {
            previous["progress"].as_f64()
        } else {
            None
        }
    } else {
        None
    };
    let mut settings = json!({});
    for (key, v) in DEFAULTS.as_object().into_iter().flatten() {
        let current = &s[key];
        if v.is_number() && current.is_number()
            || v.is_boolean() && current.is_boolean()
            || v.is_string() && current.is_string()
        {
            settings[key] = current.clone();
        }
    }
    let mut actual = Value::Null;
    if live && s["dlss5Pending"] != true {
        actual = json!({});
        for (key, field) in [
            ("stage", "Stage"),
            ("scale", "EffectiveScale"),
            ("passes", "Passes"),
            ("width", "Width"),
            ("height", "Height"),
            ("extentWidth", "ExtentWidth"),
            ("extentHeight", "ExtentHeight"),
            ("gpuMs", "GpuMs"),
        ] {
            copy(&mut actual, key, s, &format!("dlss5{field}"));
        }
    }
    let mut info = json!({"at":log["mtime"],"settings":settings,"enabled":s["dlss5"]==true,"pending":s["dlss5Pending"]==true,
        "evaluations":count,"actual":actual,"stack":{"fg":version(s,"activeProvider"),"streamline":version(s,"activeWrapper"),"ota":s["activeWrapperUsesNvidiaOta"]==true}});
    copy(&mut info, "failures", s, "dlss5Failures");
    let (state, label, detail) = standalone_state(s, now, progress, count, code, live);
    let evidence = format!(
        "PID={}; dlss5State={code}; evaluations={count}; live={}; pending={}",
        string_value(s, "pid"),
        string_value(s, "dlss5Live"),
        string_value(s, "dlss5Pending")
    );
    let mut history = json!({"count":count,"at":log["mtime"],"progress":progress});
    copy(&mut history, "fileId", log, "fileId");
    Some(
        json!({"nr":{"state":state,"label":label,"detail":detail,"at":log["mtime"],"source":log["file"],"evidence":evidence},
        "standalone":info,"history":history}),
    )
}
