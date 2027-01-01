//! Same-user desktop forwarding on a separate endpoint. No queue commands
//! or credentials are accepted here. Use the worker transport's bounded
//! frames and peer checks, with a versioned desktop-only payload.
use super::service::{recv, send_frame};
#[cfg(target_os = "linux")]
use super::unix as transport;
#[cfg(windows)]
use super::windows as transport;
use crate::{
    Code, Error, Result,
    integration::{Action, Launch, read_paths},
};
use std::{
    io::{Read, Write},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

const MAX: usize = 16 * 1024 * 1024 + 11;
const READY: u8 = 0x61;
const OPEN: u8 = 0x62;
const ACK: u8 = 0x63;

pub enum Instance {
    Forwarded,
    Independent,
    Primary(Server),
}

pub struct Server(Arc<transport::DesktopControl>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.stop();
    }
}
fn busy() -> Error {
    Error::msg(Code::Conflict, "integration.busy")
}
fn invalid() -> Error {
    Error::option("integration.protocol")
}

fn scope() -> Result<Option<String>> {
    if ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
    {
        return Ok(None);
    }
    let exe = std::env::current_exe()?;
    let stamp = crate::stamp(&exe)?;
    let mut bytes = exe.as_os_str().as_encoded_bytes().to_vec();
    bytes.push(0);
    bytes.extend_from_slice(&stamp.id.to_le_bytes());
    bytes.extend_from_slice(&stamp.size.to_le_bytes());
    bytes.extend_from_slice(&stamp.modified.unwrap_or_default().to_le_bytes());
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("WAYLAND_SOCKET").is_some() {
            return Ok(None);
        }
        let display = |name| std::env::var_os(name).filter(|s| !s.is_empty());
        if let Some(wayland) = display("WAYLAND_DISPLAY") {
            bytes.extend_from_slice(b"wayland\0");
            let socket = std::path::PathBuf::from(wayland);
            let absolute = if socket.is_absolute() {
                socket
            } else if let Some(root) = transport::runtime_root()? {
                root.join(socket)
            } else {
                return Ok(None);
            };
            bytes.extend_from_slice(absolute.as_os_str().as_encoded_bytes());
        } else if let Some(x) = display("DISPLAY") {
            bytes.extend_from_slice(b"x11\0");
            bytes.extend_from_slice(x.as_encoded_bytes());
        } else {
            return Ok(None);
        }
    }
    Ok(Some(crate::sha256_hex(&bytes)))
}

fn encode(request: &Launch) -> Result<Vec<u8>> {
    request.validate()?;
    let mut bytes = b"TABAGUI1".to_vec();
    bytes.push(request.action.index() as u8);
    bytes.push(u8::from(request.new_window));
    bytes.push(u8::from(!request.paths.is_empty()));
    if !request.paths.is_empty() {
        bytes.extend_from_slice(b"TABAPTH1");
        bytes.extend_from_slice(&(request.paths.len() as u32).to_le_bytes());
        for path in &request.paths {
            let path = path.to_str().ok_or_else(invalid)?.as_bytes();
            bytes.extend_from_slice(&(path.len() as u32).to_le_bytes());
            bytes.extend_from_slice(path);
        }
    }
    Ok(bytes)
}

fn decode(bytes: &[u8]) -> Result<Launch> {
    let Some([action, window, present, paths @ ..]) = bytes.strip_prefix(b"TABAGUI1") else {
        return Err(invalid());
    };
    let request = Launch {
        action: *Action::ALL.get(*action as usize).ok_or_else(invalid)?,
        new_window: match window {
            0 => false,
            1 => true,
            _ => return Err(invalid()),
        },
        paths: match present {
            0 if paths.is_empty() => vec![],
            1 => read_paths(paths)?,
            _ => return Err(invalid()),
        },
    };
    request.validate()?;
    Ok(request)
}

fn byte(stream: &mut transport::Stream) -> Result<u8> {
    let mut b = [0];
    stream.read_exact(&mut b)?;
    Ok(b[0])
}

fn receive_one(
    mut stream: transport::Stream,
    receive: &impl Fn(Launch) -> Result<()>,
) -> Result<()> {
    let bytes = recv(&mut stream, MAX)?;
    let request = decode(&bytes)?;
    // A client may have timed out waiting behind a stalled peer. Do not
    // deliver its request unless it is still there to accept our response.
    stream.write_all(&[READY])?;
    if byte(&mut stream)? != OPEN {
        return Err(invalid());
    }
    let response = match receive(request) {
        Ok(()) => ACK,
        Err(error) if error.code == Code::Conflict => 1,
        Err(error) if error.code == Code::Limit => 2,
        Err(error) if error.code == Code::InvalidOption => 4,
        Err(_) => 3,
    };
    stream.write_all(&[response])?;
    #[cfg(windows)]
    let _ = byte(&mut stream);
    Ok(())
}

fn forward(mut stream: transport::Stream, request: &Launch) -> Result<Instance> {
    send_frame(&mut stream, &encode(request)?, MAX)?;
    if byte(&mut stream)? != READY {
        return Err(invalid());
    }
    stream.write_all(&[OPEN])?;
    let response = byte(&mut stream)?;
    #[cfg(windows)]
    let _ = stream.write_all(&[ACK]);
    match response {
        ACK => Ok(Instance::Forwarded),
        1 => Err(busy()),
        2 => Err(Error::msg(Code::Limit, "tabs.limit")),
        3 => Err(Error::msg(Code::Unsupported, "integration.unavailable")),
        4 => Err(invalid()),
        _ => Err(invalid()),
    }
}

pub fn connect_or_listen(
    request: &Launch,
    receive: impl Fn(Launch) -> Result<()> + Send + 'static,
) -> Result<Instance> {
    let Some(key) = scope()? else {
        return Ok(Instance::Independent);
    };
    start(key, request, receive)
}

fn start(
    key: String,
    request: &Launch,
    receive: impl Fn(Launch) -> Result<()> + Send + 'static,
) -> Result<Instance> {
    let request = request.clone();
    let (tx, rx) = mpsc::sync_channel(1);
    // Keep the listener, native handles and outstanding overlapped reads on
    // their owning thread. Drop only signals the wakeup event.
    thread::Builder::new()
        .name("desktop".into())
        .spawn(move || {
            let result = (|| -> Result<()> {
                let since = Instant::now();
                let (mut listener, stop) = loop {
                    #[cfg(target_os = "linux")]
                    let bound = transport::DesktopListener::try_bind(&key)?;
                    #[cfg(windows)]
                    let bound = transport::Listener::try_bind_desktop(&key)?;
                    if let Some(bound) = bound {
                        break bound;
                    }
                    match transport::desktop_connect(&key) {
                        Ok(stream) => {
                            // Retry discovery only. After the first byte is sent
                            // the result is authoritative, even for lost replies.
                            let _ = tx.send(forward(stream, &request));
                            return Ok(());
                        }
                        Err(error) if since.elapsed() >= Duration::from_secs(1) => {
                            return Err(error);
                        }
                        Err(_) => thread::sleep(Duration::from_millis(20)),
                    }
                };
                let stop = Arc::new(stop);
                if tx
                    .send(Ok(Instance::Primary(Server(stop.clone()))))
                    .is_err()
                {
                    return Ok(());
                }
                drop(request);
                loop {
                    #[cfg(target_os = "linux")]
                    let Some(stream) = listener.accept()? else {
                        break;
                    };
                    #[cfg(windows)]
                    let Some(stream) = listener.accept_desktop(&stop)? else {
                        if stop.stopped() {
                            break;
                        }
                        continue;
                    };
                    let _ = receive_one(stream, &receive);
                }
                Ok(())
            })();
            if let Err(error) = result {
                let _ = tx.try_send(Err(error));
            }
        })?;
    rx.recv().map_err(|_| busy())?
}

#[cfg(test)]
mod tests;
