//! Local game pipe. Connection failures are scoped to one client. A new
//! listener must exist before the old instance is handed to a session.
use super::protocol;
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{io, time::Duration};
use tokio::{
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    time::Instant,
};
use windows_sys::Win32::Foundation::{ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED};

pub(super) struct Listener {
    server: NamedPipeServer,
    name: String,
}
impl Listener {
    pub fn new(name: String) -> io::Result<Self> {
        let server = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&name)?;
        Ok(Self { server, name })
    }

    pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        loop {
            // A client can open and immediately close an instance before
            // ConnectNamedPipe runs. Retire only that instance in this case.
            let connected = match self.server.connect().await {
                Ok(()) => true,
                Err(err)
                    if matches!(
                        err.raw_os_error().map(|code| code as u32),
                        Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED)
                    ) =>
                {
                    false
                }
                Err(err) => return Err(err),
            };
            let replacement = ServerOptions::new()
                .reject_remote_clients(true)
                .create(&self.name)?;
            let client = std::mem::replace(&mut self.server, replacement);
            if connected {
                return Ok(client);
            }
        }
    }
}

pub(super) fn may_take_over(last_seen: Instant) -> bool {
    last_seen.elapsed() >= Duration::from_secs(5)
}

struct Rate {
    start: Instant,
    limit: u32,
    count: u32,
}
impl Rate {
    fn new(limit: u32) -> Self {
        Self {
            start: Instant::now(),
            limit,
            count: 0,
        }
    }
    fn allow(&mut self) -> bool {
        if self.start.elapsed() > Duration::from_secs(1) {
            self.start = Instant::now();
            self.count = 0;
        }
        self.count += 1;
        self.count <= self.limit
    }
}

pub(super) enum Incoming {
    Status,
    Hello(Vec<u8>),
    Events(Vec<Value>),
    None,
}

pub(super) struct Session {
    id: u64,
    down: bool,
    greeted: bool,
    inputs: Rate,
    commands: Rate,
    pub status: Value,
    pub in_flight: Option<u32>,
}
impl Session {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            down: false,
            greeted: false,
            inputs: Rate::new(500),
            commands: Rate::new(240),
            status: Value::Null,
            in_flight: None,
        }
    }

    pub fn command(&mut self, command: &Value) -> Option<Vec<u8>> {
        if self.status.is_null() || command["session"] != self.id || !self.commands.allow() {
            return None;
        }
        protocol::command(&self.status, command).ok()
    }

    /// Return the exact bytes consumed or leave an incomplete record untouched.
    pub fn read(&mut self, bytes: &[u8]) -> Result<Option<(usize, Incoming)>> {
        if bytes.len() < 8 {
            return Ok(None);
        }
        if protocol::word(bytes) == protocol::STATUS {
            let length = protocol::word(&bytes[4..]) as usize;
            ensure!(length <= 60_000, "Status limit");
            let Some(data) = bytes.get(8..8 + length) else {
                return Ok(None);
            };
            self.status = protocol::status(serde_json::from_slice(data)?, self.id)?;
            return Ok(Some((8 + length, Incoming::Status)));
        }
        let Some(packet) = bytes.get(..20) else {
            return Ok(None);
        };
        ensure!(self.inputs.allow(), "Input rate limit");
        let event = match protocol::input(packet, &mut self.down)? {
            protocol::Input::Hello(reply) if !self.greeted => {
                self.greeted = true;
                Incoming::Hello(reply)
            }
            protocol::Input::Hello(_) => Incoming::None,
            protocol::Input::Ack(id) => {
                if self.in_flight == Some(id) {
                    self.in_flight = None;
                }
                Incoming::None
            }
            protocol::Input::Events(events) => Incoming::Events(events),
        };
        Ok(Some((20, event)))
    }
}

#[cfg(test)]
mod tests;
