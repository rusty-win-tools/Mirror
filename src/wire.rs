use crate::pixels;
use anyhow::{Context, Result, bail, ensure};
use pulse_ui::egui::ColorImage;
use snow::{Builder, TransportState};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const IO_TIMEOUT: Duration = Duration::from_secs(10);
const USER_TIMEOUT: Duration = Duration::from_secs(120);
const CHUNK: usize = 60 * 1024;
const TAG: usize = 16;
const PING: u8 = 0;
const FRAME: u8 = 1;
const ACK: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Send,
    Receive,
}

#[derive(Default)]
pub struct Control {
    approved: AtomicBool,
    cancelled: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
}

impl Control {
    pub fn stop(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.disconnect();
    }

    pub fn disconnect(&self) {
        if let Some(stream) = self.socket.lock().unwrap().take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    pub fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub fn check(&self) -> Result<()> {
        ensure!(!self.stopped(), "Stopped.");
        Ok(())
    }

    pub fn approve(&self) {
        self.approved.store(true, Ordering::Release);
    }

    pub fn approved(&self) -> bool {
        self.approved.load(Ordering::Acquire)
    }
}

fn local(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}

pub fn addresses() -> io::Result<Vec<Ipv4Addr>> {
    let mut ips = if_addrs::get_if_addrs()?
        .into_iter()
        .filter_map(|adapter| match adapter.addr {
            if_addrs::IfAddr::V4(v) if local(v.ip) && !v.ip.is_loopback() => Some(v.ip),
            _ => None,
        })
        .collect::<Vec<_>>();
    ips.sort_unstable_by_key(|ip| (ip.is_link_local(), *ip));
    ips.dedup();
    Ok(ips)
}

pub fn endpoint(text: &str) -> Result<SocketAddrV4> {
    let addr = text
        .trim()
        .parse::<SocketAddrV4>()
        .context("Enter the exact IPv4 address and port from Receive.")?;
    ensure!(
        local(*addr.ip()) && addr.port() > 0,
        "Use a private or link-local IPv4 address and a valid port."
    );
    Ok(addr)
}

pub fn connect(addr: SocketAddrV4) -> Result<TcpStream> {
    ensure!(local(*addr.ip()) && addr.port() > 0, "Invalid receiver.");
    TcpStream::connect_timeout(&addr.into(), Duration::from_secs(6))
        .context("Cannot reach this invitation. Check the address, port and local network")
}

pub fn listen(
    ip: Ipv4Addr,
    control: &Control,
    ready: impl FnOnce(SocketAddr, Instant),
) -> Result<TcpStream> {
    ensure!(local(ip), "Choose a local network address.");
    let listener = TcpListener::bind((ip, 0)).context("Cannot listen on the chosen address")?;
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + USER_TIMEOUT;
    ready(listener.local_addr()?, deadline);
    loop {
        control.check()?;
        ensure!(
            Instant::now() < deadline,
            "Invitation expired. Create a new one to try again."
        );
        match listener.accept() {
            Ok((stream, SocketAddr::V4(peer))) if local(*peer.ip()) => {
                stream.set_nonblocking(false)?;
                return Ok(stream);
            }
            Ok(_) => bail!("Only local IPv4 senders are allowed."),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50))
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn write_record(io: &mut impl Write, bytes: &[u8]) -> Result<()> {
    io.write_all(&u16::try_from(bytes.len())?.to_be_bytes())?;
    io.write_all(bytes)?;
    Ok(())
}

fn read_record(io: &mut impl Read, buffer: &mut [u8]) -> Result<usize> {
    let mut size = [0; 2];
    io.read_exact(&mut size)?;
    let size = u16::from_be_bytes(size) as usize;
    ensure!(
        (1..=buffer.len()).contains(&size),
        "Invalid Mirror record length."
    );
    io.read_exact(&mut buffer[..size])?;
    Ok(size)
}

fn handshake(stream: &mut TcpStream, role: Role) -> Result<(TransportState, String)> {
    let builder = Builder::new("Noise_XX_25519_ChaChaPoly_SHA256".parse()?)
        .prologue(b"Rusty Mirror 1 / direct JPEG")?;
    let keys = builder.generate_keypair()?;
    let builder = builder.local_private_key(&keys.private)?;
    let mut noise = match role {
        Role::Send => builder.build_initiator()?,
        Role::Receive => builder.build_responder()?,
    };
    let mut packet = [0; 512];
    while !noise.is_handshake_finished() {
        if noise.is_my_turn() {
            let n = noise.write_message(&[], &mut packet)?;
            write_record(stream, &packet[..n])?;
        } else {
            let n = read_record(stream, &mut packet)?;
            ensure!(
                noise.read_message(&packet[..n], &mut [0; 512])? == 0,
                "Unexpected pairing data."
            );
        }
    }
    // Both users compare the same 96 bits of this session's completed Noise transcript.
    let code = noise.get_handshake_hash()[..12]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| format!("{:02X}{:02X}", b[0], b[1]))
        .collect::<Vec<_>>()
        .join(" ");
    Ok((noise.into_transport_mode()?, code))
}

pub struct Picture {
    pub image: ColorImage,
    pub bytes: usize,
}

pub struct Channel {
    socket: TcpStream,
    noise: TransportState,
    ciphertext: Vec<u8>,
    plaintext: Vec<u8>,
}

impl Channel {
    pub fn pair(
        mut stream: TcpStream,
        role: Role,
        control: &Control,
        show: impl FnOnce(String, Instant),
    ) -> Result<Self> {
        *control.socket.lock().unwrap() = Some(stream.try_clone()?);
        control.check()?;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        let (noise, code) =
            handshake(&mut stream, role).context("Secure Mirror handshake failed")?;
        let mut channel = Self {
            socket: stream,
            noise,
            ciphertext: vec![0; CHUNK + TAG],
            plaintext: vec![0; CHUNK],
        };
        let deadline = Instant::now() + USER_TIMEOUT;
        show(code, deadline);
        channel.confirm(role, control, deadline)?;
        Ok(channel)
    }

    fn confirm(&mut self, role: Role, control: &Control, deadline: Instant) -> Result<()> {
        let (mine, theirs) = match role {
            Role::Send => (b"send", b"view"),
            Role::Receive => (b"view", b"send"),
        };
        let (mut sent, mut received) = (false, false);
        self.socket
            .set_read_timeout(Some(Duration::from_millis(100)))?;
        while !sent || !received {
            control.check()?;
            ensure!(
                Instant::now() < deadline,
                "Pairing expired before both approvals."
            );
            if control.approved() && !sent {
                self.write(mine)?;
                sent = true;
                if received {
                    break;
                }
            }

            match self.socket.peek(&mut [0]) {
                Ok(0) => bail!("The other device cancelled pairing."),
                Ok(_) => {
                    ensure!(!received, "Unexpected data before approval.");
                    self.socket.set_read_timeout(Some(IO_TIMEOUT))?;
                    ensure!(self.read(4)? == theirs, "Unexpected approval.");
                    received = true;
                    self.socket
                        .set_read_timeout(Some(Duration::from_millis(100)))?;
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) => {}
                Err(e) => return Err(e.into()),
            }
        }
        self.socket.set_read_timeout(Some(IO_TIMEOUT))?;
        control.check()
    }

    fn write(&mut self, message: &[u8]) -> Result<()> {
        let n = self.noise.write_message(message, &mut self.ciphertext)?;
        write_record(&mut self.socket, &self.ciphertext[..n])
    }

    fn read(&mut self, max: usize) -> Result<&[u8]> {
        let n = read_record(&mut self.socket, &mut self.ciphertext[..max + TAG])?;
        ensure!(n > TAG, "Empty encrypted record.");
        let n = self
            .noise
            .read_message(&self.ciphertext[..n], &mut self.plaintext)?;
        Ok(&self.plaintext[..n])
    }

    pub fn send_frame(&mut self, size: [usize; 2], jpeg: &[u8]) -> Result<()> {
        pixels::validate(size, jpeg.len())?;
        let mut header = [FRAME; 9];
        header[1..3].copy_from_slice(&(size[0] as u16).to_be_bytes());
        header[3..5].copy_from_slice(&(size[1] as u16).to_be_bytes());
        header[5..].copy_from_slice(&(jpeg.len() as u32).to_be_bytes());
        self.write(&header)?;
        for chunk in jpeg.chunks(CHUNK) {
            self.write(chunk)?;
        }
        self.wait_for_ack()
    }

    pub fn heartbeat(&mut self) -> Result<()> {
        self.write(&[PING])?;
        self.wait_for_ack()
    }

    fn wait_for_ack(&mut self) -> Result<()> {
        ensure!(self.read(1)? == [ACK], "Expected a frame receipt.");
        Ok(())
    }

    pub fn receive(&mut self) -> Result<Option<Picture>> {
        let header = self.read(9)?;
        if header == [PING] {
            self.write(&[ACK])?;
            return Ok(None);
        }
        let &[FRAME, a, b, c, d, i, j, k, l] = header else {
            bail!("Invalid Mirror frame header.");
        };
        let size = [
            u16::from_be_bytes([a, b]) as usize,
            u16::from_be_bytes([c, d]) as usize,
        ];
        let bytes = u32::from_be_bytes([i, j, k, l]) as usize;
        pixels::validate(size, bytes)?;
        let mut jpeg = Vec::with_capacity(bytes);
        while jpeg.len() < bytes {
            let length = CHUNK.min(bytes - jpeg.len());
            let chunk = self.read(length)?;
            ensure!(chunk.len() == length, "Incomplete frame.");
            jpeg.extend_from_slice(chunk);
        }
        let image = pixels::decode(&jpeg, size).context("Invalid JPEG image")?;
        // One frame in flight; never build up a backlog on a slow receiver.
        self.write(&[ACK])?;
        Ok(Some(Picture { image, bytes }))
    }
}

#[cfg(test)]
mod tests;
