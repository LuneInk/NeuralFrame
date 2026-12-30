//! Wire format shared with overlay/overlay.cpp. No game path or executable crosses this pipe.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::HashSet;

pub const STATUS: u32 = 0x31534c44;
const HELLO: u32 = 0x4c414231;
const KEYS: [&str; 23] = [
    "Tab",
    "Left",
    "Right",
    "Up",
    "Down",
    "Space",
    "Return",
    "Tab",
    "Backspace",
    "Delete",
    "A",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    ".",
    "-",
];

pub fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}
fn packet(words: [u32; 6]) -> Vec<u8> {
    words.into_iter().flat_map(u32::to_le_bytes).collect()
}

#[derive(Debug, PartialEq)]
pub enum Input {
    Hello(Vec<u8>),
    Ack(u32),
    Events(Vec<Value>),
}

pub fn input(bytes: &[u8], down: &mut bool) -> Result<Input> {
    ensure!(
        bytes.len() == 20 && word(bytes) == 0x31494c44,
        "Invalid input header"
    );
    let action = word(&bytes[4..]);
    let x = word(&bytes[8..]) as i32;
    let y = word(&bytes[12..]) as i32;
    let v = word(&bytes[16..]);
    let value = v as i32;
    ensure!(
        action <= 6 && x.unsigned_abs() <= 8192 && y.unsigned_abs() <= 8192 && value != i32::MIN,
        "Invalid input"
    );
    if action == 0 {
        if x == 0 && y == 0 && (HELLO..=HELLO + 3).contains(&v) {
            return Ok(Input::Hello(packet([
                0x31484c44,
                1,
                (2 << (v - HELLO)) - 1,
                0,
                0,
                0,
            ])));
        }
        return Ok(Input::Ack(v));
    }
    if action == 2 {
        *down = true
    }
    if matches!(action, 3 | 6) {
        *down = false
    }
    let events = match action {
        1..=3 => vec![
            json!({"type":(["","mouseMove","mouseDown","mouseUp"][action as usize]),"x":x,"y":y,
           "modifiers":if *down{json!(["leftButtonDown"])}else{json!([])}}),
        ],
        4 => {
            ensure!(value.unsigned_abs() <= 1200, "Invalid wheel");
            vec![json!({"type":"mouseWheel","x":x,"y":y,"deltaY":value})]
        }
        5 => {
            let key = KEYS.get(v as usize).context("Invalid key")?;
            let modifiers = match v {
                7 => json!(["shift"]),
                10 => json!(["control"]),
                _ => json!([]),
            };
            let mut events = vec![json!({"type":"keyDown","keyCode":key,"modifiers":modifiers})];
            if v >= 11 {
                events.push(json!({"type":"char","keyCode":key}))
            }
            events.push(json!({"type":"keyUp","keyCode":key,"modifiers":modifiers}));
            events
        }
        _ => vec![release()],
    };
    Ok(Input::Events(events))
}
pub fn release() -> Value {
    json!({"type":"mouseUp","x":-1,"y":-1})
}

fn integer(v: &Value) -> Result<u32> {
    let x = v.as_f64().context("Expected number")?;
    ensure!(
        x.fract() == 0.0 && (0.0..=u32::MAX as f64).contains(&x),
        "Invalid integer"
    );
    Ok(x as u32)
}
fn text(v: &Value, max: usize) -> Result<&str> {
    v.as_str()
        .filter(|s| s.encode_utf16().count() <= max)
        .context("Invalid label")
}
fn number(v: &Value) -> Result<f64> {
    v.as_f64()
        .filter(|x| x.abs() <= 2e6)
        .context("Invalid range")
}

fn tools(value: &Value, group: &str) -> Result<()> {
    let items = value[group].as_array().context("Invalid tool list")?;
    match group {
        "nrTools" => ensure!(matches!(items.len(), 11 | 15), "Invalid RenoDX status"),
        "feedTools" => ensure!((1..=24).contains(&items.len()), "Invalid Feeder status"),
        _ => ensure!(items.len() <= 100, "Invalid runtime status"),
    }
    let mut ids = HashSet::new();
    for (i, t) in items.iter().enumerate() {
        let id = integer(&t["id"])?;
        let kind = integer(&t["kind"])?;
        let available = t["available"].as_bool().context("Invalid availability")?;
        let effect = text(&t["effect"], if group == "tools" { 128 } else { 32 })?;
        text(&t["name"], 128)?;
        let min = number(&t["min"])?;
        let max = number(&t["max"])?;
        let current = number(&t["value"])?;
        ensure!(min < max && number(&t["step"])? > 0., "Invalid tool range");
        match group {
            "nrTools" => {
                let expected = match i {
                    12.. => 4,
                    2 | 3 | 10 | 11 => 1,
                    _ => 0,
                };
                ensure!(
                    id == 101 + i as u32 && kind == expected && effect.starts_with("RenoDX"),
                    "Invalid RenoDX tool"
                );
                if kind == 4 {
                    let options = t["options"].as_array().context("Missing choices")?;
                    ensure!(
                        options.len() <= 16 && current.fract() == 0.0,
                        "Invalid choices"
                    );
                    for entry in options {
                        text(entry, 128)?;
                    }
                    if available {
                        ensure!(
                            options.len() >= 2
                                && min == 0.
                                && max == options.len() as f64 - 1.
                                && (0.0..=max).contains(&current),
                            "Invalid choice range"
                        )
                    }
                }
            }
            "feedTools" => ensure!(
                id == 301 + i as u32
                    && kind == u32::from(i == 0)
                    && effect
                        .strip_prefix("Feeder ")
                        .and_then(|s| s.as_bytes().first())
                        .is_some_and(u8::is_ascii_digit),
                "Invalid Feeder tool"
            ),
            _ => ensure!(
                (1..=100).contains(&id) && ids.insert(id) && kind <= 2,
                "Invalid tool"
            ),
        }
    }
    Ok(())
}

pub fn status(value: Value, session: u64) -> Result<Value> {
    let epoch = integer(&value["epoch"])?;
    ensure!(
        epoch > 0 && value["effects"].is_boolean(),
        "Invalid runtime status"
    );
    tools(&value, "tools")?;
    let mut result = json!({"epoch":epoch,"effects":value["effects"],"tools":value["tools"],"nrAvailable":false,"session":session});
    if let Some(badge) = value.get("badge") {
        ensure!(badge.is_boolean(), "Invalid badge");
        result["badge"] = badge.clone();
        result["tools"]
            .as_array_mut()
            .unwrap()
            .retain(|t| t["id"].as_f64() != Some(50.));
    }
    if value.get("nrTools").is_some() {
        tools(&value, "nrTools")?;
        ensure!(
            value["nrAvailable"].is_boolean() && value["nrEnabled"].is_boolean(),
            "Invalid RenoDX status"
        );
        text(&value["nrReason"], 160)?;
        for key in ["nrTools", "nrAvailable", "nrEnabled", "nrReason"] {
            result[key] = value[key].clone()
        }
    }
    if value.get("feedTools").is_some() {
        tools(&value, "feedTools")?;
        ensure!(value["feedPresent"].is_boolean(), "Invalid Feeder status");
        text(&value["feedReason"], 180)?;
        for key in ["feedTools", "feedPresent", "feedReason"] {
            result[key] = value[key].clone()
        }
    }
    Ok(result)
}

pub fn command(status: &Value, c: &Value) -> Result<Vec<u8>> {
    let epoch = integer(&status["epoch"])?;
    ensure!(
        c["session"].as_u64() == status["session"].as_u64() && integer(&c["epoch"])? == epoch,
        "Stale command"
    );
    let id = integer(&c["id"])?;
    let kind = integer(&c["kind"])?;
    let value = number(&c["value"])?;
    let special = id == 0
        || (id == 200 && status["nrTools"].is_array())
        || (id == 50 && status["badge"].is_boolean());
    if special {
        ensure!(kind == if id == 0 { 3 } else { 1 }, "Invalid switch");
    } else {
        let group = match id {
            301.. => {
                ensure!(status["feedPresent"] == true, "No Feeder");
                "feedTools"
            }
            101.. => {
                ensure!(status["nrAvailable"] == true, "No RenoDX");
                "nrTools"
            }
            _ => "tools",
        };
        let t = status[group]
            .as_array()
            .and_then(|a| a.iter().find(|t| t["id"].as_f64() == Some(id as f64)))
            .context("Missing tool")?;
        ensure!(
            t["available"] == true
                && kind == integer(&t["kind"])?
                && (number(&t["min"])?..=number(&t["max"])?).contains(&value),
            "Unsupported command"
        );
        if id >= 301 && number(&t["step"])? == 1. {
            ensure!(value.fract() == 0., "Integer setting required")
        }
    }
    ensure!(
        match kind {
            0 => true,
            4 => value.fract() == 0.,
            _ => value == 0. || value == 1.,
        },
        "Invalid command value"
    );
    Ok(packet([
        0x31434c44,
        1,
        epoch,
        id,
        kind,
        (value as f32).to_bits(),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn four_hello_versions_and_input_bounds() {
        for i in 0..4 {
            let mut p = packet([0x31494c44, 0, 0, 0, HELLO + i, 0]);
            p.truncate(20);
            assert_eq!(
                input(&p, &mut false).unwrap(),
                Input::Hello(packet([0x31484c44, 1, [1, 3, 7, 15][i as usize], 0, 0, 0]))
            );
        }
        for (a, x, v) in [
            (4, 0, 1201),
            (5, 0, 23),
            (3, 8193, 0),
            (1, i32::MIN as u32, 0),
            (7, 0, 0),
        ] {
            assert!(input(&packet([0x31494c44, a, x, 0, v, 0])[..20], &mut false).is_err());
        }
    }
    #[test]
    fn tools_require_live_session_and_correct_kind() {
        let t = json!({"id":50,"kind":0,"effect":"sample","name":"foo","min":0,"max":1,"value":0,"step":0.1,"available":true});
        let mut v = json!({"effects":true,"epoch":6,"badge":true,"tools":[t]});
        let s = status(v.clone(), 42).unwrap();
        assert_eq!(s["tools"], json!([]));
        let mut c = json!({"id":50,"kind":1,"value":1,"epoch":6,"session":42});
        assert_eq!(
            command(&s, &c).unwrap(),
            packet([0x31434c44, 1, 6, 50, 1, 1f32.to_bits()])
        );
        for key in ["session", "epoch", "kind", "id", "value"] {
            let valid = c[key].take();
            c[key] = json!(999);
            assert!(command(&s, &c).is_err());
            c[key] = valid;
        }
        v["tools"].as_array_mut().unwrap().push(t);
        assert!(status(v, 42).is_err());
    }

    fn feeder(count: usize, effect: &str) -> Value {
        let tools = (0..count)
            .map(|i| {
                json!({
                    "id":301+i,"kind":u32::from(i==0),"name":format!("Tool {i}"),"effect":effect,
                    "min":if i==5 {-1}else{0},"max":1,"step":if i==2 {0.01}else{1.0},
                    "value":0,"available":i!=0
                })
            })
            .collect::<Vec<_>>();
        json!({"epoch":17,"effects":true,"tools":[],"feedPresent":true,"feedReason":"","feedTools":tools})
    }

    #[test]
    fn feeder_is_identified_by_schema_and_bounds_across_releases() {
        for count in [1, 8, 10, 12, 24] {
            for effect in [
                "Feeder 0.12.0",
                "Feeder 0.15.1",
                "Feeder 1.17.0",
                "Feeder 1.19.0-rc.1",
            ] {
                let live = status(feeder(count, effect), 13).unwrap();
                assert_eq!(live["feedTools"].as_array().unwrap().len(), count);
            }
        }
        for invalid in [
            feeder(0, "Feeder 1"),
            feeder(25, "Feeder 1"),
            feeder(8, "RenoDX v4.7"),
            feeder(8, "Feeder preview"),
        ] {
            assert!(status(invalid, 13).is_err());
        }
        for (key, value) in [
            ("id", json!(305)),
            ("kind", json!(1)),
            ("name", json!("🌲".repeat(65))),
            ("step", json!(0)),
        ] {
            let mut invalid = feeder(8, "Feeder 1.17.0");
            invalid["feedTools"][1][key] = value;
            assert!(status(invalid, 13).is_err());
        }
        let mut live = status(feeder(12, "Feeder 1.17.0"), 13).unwrap();
        let cmd = |id, value| json!({"session":13,"epoch":17,"id":id,"kind":if id==301 {1} else {0},"value":value});
        for (id, value) in [(301, 1.), (302, 0.5), (306, -0.5), (313, 1.), (303, 1.01)] {
            assert!(command(&live, &cmd(id, value)).is_err());
        }
        for (id, value) in [(302, 1.), (303, 0.25), (306, -1.)] {
            assert_eq!(
                command(&live, &cmd(id, value)).unwrap(),
                packet([0x31434c44, 1, 17, id, 0, (value as f32).to_bits()])
            );
        }
        live["feedPresent"] = false.into();
        assert!(command(&live, &cmd(302, 1.)).is_err());
    }

    #[test]
    fn renodx_probe_works_while_choices_wait_for_the_consumer() {
        let tools = (0..15)
            .map(|i| {
                let mut t = json!({"id":101+i,"effect":"RenoDX v4.7","name":format!("Control {i}"),
                "kind":match i {12.. => 4, 2 | 3 | 10 | 11 => 1, _ => 0},
                "min":0,"max":1,"step":1,"value":0,"available":true});
                if i >= 12 {
                    t["options"] = json!(["低", "高"]);
                }
                t
            })
            .collect::<Vec<_>>();
        let mut info = json!({"epoch":1,"effects":false,"tools":[],"nrEnabled":false,"nrAvailable":false,
            "nrReason":"not loaded","nrTools":tools});
        let startup = status(info.clone(), 7).unwrap();
        let enable = json!({"session":7,"epoch":1,"id":200,"kind":1,"value":1});
        assert!(command(&startup, &enable).is_ok());
        let mut select = json!({"session":7,"epoch":1,"id":114,"kind":4,"value":1});
        assert!(command(&startup, &select).is_err());
        info["nrAvailable"] = true.into();
        let live = status(info.clone(), 7).unwrap();
        assert!(command(&live, &select).is_ok());
        select["value"] = json!(0.5);
        assert!(command(&live, &select).is_err());
        info["nrTools"][13]["options"] = json!([]);
        assert!(status(info.clone(), 7).is_err());
        info["nrTools"].as_array_mut().unwrap().truncate(11);
        assert!(status(info, 7).is_ok());
    }
}
