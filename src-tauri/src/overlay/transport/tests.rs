use super::*;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::ClientOptions,
    time::timeout,
};

fn input(action: u32, value: u32) -> Vec<u8> {
    [0x31494c44, action, 0, 0, value]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect()
}
fn status() -> Vec<u8> {
    let body = br#"{"epoch":10,"effects":true,"tools":[]}"#;
    [
        protocol::STATUS.to_le_bytes().as_slice(),
        &(body.len() as u32).to_le_bytes(),
        body,
    ]
    .concat()
}

#[test]
fn partial_packets_hello_and_ack_are_strictly_session_scoped() -> Result<()> {
    let hello = input(0, 0x4c414234);
    let live = status();
    let mut first = Session::new(1);
    for packet in [&hello, &live] {
        for i in 0..packet.len() {
            assert!(first.read(&packet[..i])?.is_none());
        }
    }
    assert!(first.status.is_null());
    let combined = [hello.clone(), live.clone()].concat();
    let Some((size, Incoming::Hello(reply))) = first.read(&combined)? else {
        panic!("missing hello")
    };
    assert_eq!(size, 20);
    assert_eq!(protocol::word(&reply[8..]), 15);
    assert!(matches!(
        first.read(&combined[size..])?,
        Some((_, Incoming::Status))
    ));
    assert_eq!(first.status["session"], 1);
    assert!(matches!(first.read(&hello)?, Some((_, Incoming::None))));
    first.in_flight = Some(77);
    first.read(&input(0, 76))?;
    assert_eq!(first.in_flight, Some(77));
    first.read(&input(0, 77))?;
    assert!(first.in_flight.is_none());
    let c = json!({"epoch":10,"session":1,"id":0,"kind":3,"value":0});
    assert!(first.command(&c).is_some());
    let mut next = Session::new(2);
    next.read(&live)?;
    for _ in 0..300 {
        assert!(next.command(&c).is_none())
    }
    let current = json!({"epoch":10,"session":2,"id":0,"kind":3,"value":0});
    for _ in 0..240 {
        assert!(next.command(&current).is_some())
    }
    assert!(next.command(&current).is_none());
    Ok(())
}

#[test]
fn invalid_clients_do_not_leave_pressed_buttons_or_bypass_input_limits() -> Result<()> {
    let mut session = Session::new(12);
    for (action, pressed) in [
        (2, true),
        (1, true),
        (3, false),
        (2, true),
        (6, false),
        (1, false),
    ] {
        let Some((_, Incoming::Events(events))) = session.read(&input(action, 0))? else {
            panic!("missing input")
        };
        assert_eq!(session.down, pressed);
        if action == 6 {
            assert_eq!(events[0], protocol::release())
        }
    }
    let mut flooded = Session::new(13);
    let ack = input(0, 1);
    for _ in 0..500 {
        flooded.read(&ack)?;
    }
    assert!(flooded.read(&ack).is_err());
    let mut clean = Session::new(14);
    let oversized = [protocol::STATUS.to_le_bytes(), 60_001u32.to_le_bytes()].concat();
    assert!(clean.read(&oversized).is_err());
    let mut corrupt = status();
    corrupt[8] = 0;
    assert!(clean.read(&corrupt).is_err());
    assert!(clean.status.is_null());
    assert!(!may_take_over(Instant::now()));
    assert!(may_take_over(Instant::now() - Duration::from_secs(5)));
    Ok(())
}

#[tokio::test]
async fn local_pipe_recovers_from_abandoned_connect_and_accepts_another_game() -> Result<()> {
    // Use a private random name unrelated to the installed profile. No UI,
    // real add-on or game process is involved.
    let name = format!(
        r"\\.\pipe\NeuralFrame-Test-overlay-{}",
        uuid::Uuid::new_v4().simple()
    );
    let mut listener = Listener::new(name.clone())?;
    assert!(Listener::new(name.clone()).is_err());
    timeout(Duration::from_secs(5), async {
        let abandoned = ClientOptions::new().open(&name)?;
        drop(abandoned);
        // Depending on timing the first connection can get as far as a
        // successful accept followed by immediate EOF.
        let client = async {
            loop {
                match ClientOptions::new().open(&name) {
                    Ok(mut client) => {
                        client.write_all(&input(0, 0x4c414234)).await?;
                        let mut bytes = [0; 24];
                        client.read_exact(&mut bytes).await?;
                        assert_eq!(protocol::word(&bytes), 0x31484c44);
                        return Ok::<_, anyhow::Error>(());
                    }
                    Err(e)
                        if e.raw_os_error()
                            == Some(windows_sys::Win32::Foundation::ERROR_PIPE_BUSY as i32) =>
                    {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        };
        let serve = async {
            loop {
                let mut pipe = listener.accept().await?;
                let mut bytes = [0; 20];
                if pipe.read_exact(&mut bytes).await.is_err() {
                    continue;
                }
                let Some((_, Incoming::Hello(reply))) = Session::new(1).read(&bytes)? else {
                    panic!("invalid hello")
                };
                pipe.write_all(&reply).await?;
                let mut end = [0; 1];
                let _ = pipe.read(&mut end).await;
                return Ok::<_, anyhow::Error>(());
            }
        };
        tokio::try_join!(client, serve)?;
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    Ok(())
}
