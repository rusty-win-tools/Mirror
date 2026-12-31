use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusty_mirror_engine::{
    pixels::{self, ColorImage, MAX_JPEG},
    wire::{self, Channel, Control, Role},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs, io,
    net::{Ipv4Addr, SocketAddrV4},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{IsIconic, IsWindowVisible},
};

#[derive(Clone, Copy, Deserialize, Serialize)]
enum Quality {
    Economy,
    Balanced,
    Sharp,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    quality: Quality,
    fps: u8,
    cursor: bool,
}

impl Settings {
    fn parse(value: &Value) -> Result<Self> {
        let settings: Self = serde_json::from_value(value.clone())?;
        ensure!(
            (5..=30).contains(&settings.fps),
            "Choose a frame rate from 5 to 30."
        );
        Ok(settings)
    }

    fn bounds(self) -> [usize; 2] {
        match self.quality {
            Quality::Economy => [960, 540],
            Quality::Balanced => [1280, 720],
            Quality::Sharp => [1920, 1080],
        }
    }
}

fn defaults() -> Result<Value> {
    let path = crate::data_dir()?.join("picture.json");
    let data = match path.symlink_metadata() {
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.len() <= 4096,
                "Invalid picture defaults file."
            );
            fs::read(path)?
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(json!(Settings {
                quality: Quality::Balanced,
                fps: 15,
                cursor: true
            }));
        }
        Err(e) => return Err(e.into()),
    };
    Ok(json!(Settings::parse(&serde_json::from_slice(&data)?)?))
}

fn save_choice(request: &Value, current: Result<Value>) -> Result<Settings> {
    let replacement = Settings::parse(&request["settings"])?;
    match current {
        Ok(saved) => ensure!(
            request["original"] == saved && request["replaceUnreadable"] != true,
            "Picture defaults changed. Reload and review them before saving."
        ),
        Err(_) => ensure!(
            request["replaceUnreadable"] == true,
            "Could not read the saved defaults. Reload them before confirming a replacement."
        ),
    }
    Ok(replacement)
}

enum Target {
    Send(SocketAddrV4, isize, Settings),
    Receive(Ipv4Addr),
}

struct Review {
    id: u64,
    target: Target,
    created: Instant,
}

impl Review {
    fn accept(self, request: &Value) -> Result<Target> {
        ensure!(
            request["confirmed"] == true
                && request["review"].as_u64() == Some(self.id)
                && self.created.elapsed() < Duration::from_secs(120)
                && matches!(
                    (request["op"].as_str(), &self.target),
                    (Some("share"), Target::Send(..)) | (Some("invite"), Target::Receive(_))
                ),
            "Review and confirm this connection again."
        );
        Ok(self.target)
    }
}

fn visible(hwnd: isize) -> Result<()> {
    let window = HWND(hwnd as _);
    ensure!(
        hwnd != 0 && unsafe { IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() },
        "Sharing stopped because the sender was hidden or minimized."
    );
    Ok(())
}

enum Stage {
    Connecting,
    Listening(String, Instant),
    Comparing(String, String, Instant),
    Live(String, Instant),
}

impl Stage {
    fn approve(&self, control: &Control, code: &str) -> Result<()> {
        let Self::Comparing(_, shown, until) = self else {
            bail!("Wait for a paired connection.");
        };
        ensure!(
            !control.approved() && !control.stopped() && Instant::now() < *until && shown == code,
            "This pairing is no longer awaiting that approval."
        );
        control.approve();
        Ok(())
    }
}

#[derive(Default)]
struct Rates {
    last: Duration,
    frames: u64,
    bytes: u64,
    fps: f64,
    bytes_per_second: u64,
}

impl Rates {
    fn update(&mut self, elapsed: Duration, frames: u64, bytes: u64) {
        let interval = elapsed.saturating_sub(self.last).as_secs_f64();
        if interval < 1. {
            return;
        }
        self.fps = frames.saturating_sub(self.frames) as f64 / interval;
        self.bytes_per_second = (bytes.saturating_sub(self.bytes) as f64 / interval) as u64;
        self.frames = frames;
        self.bytes = bytes;
        self.last = elapsed;
    }
}

struct Progress {
    stage: Stage,
    rates: Rates,
    frames: u64,
    bytes: u64,
    last: Option<Instant>,
    size: [usize; 2],
    jpeg: Option<Vec<u8>>,
}

impl Progress {
    fn frame(&mut self, size: [usize; 2], bytes: usize, jpeg: Option<Vec<u8>>) {
        self.size = size;
        self.frames += 1;
        self.bytes += bytes as u64;
        self.last = Some(Instant::now());
        self.jpeg = jpeg;
    }
}

struct Worker {
    control: Arc<Control>,
    progress: Arc<Mutex<Progress>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.control.disconnect();
    }
}

impl Worker {
    fn run(&self, target: Target, input: Receiver<ColorImage>) -> Result<()> {
        self.control.check()?;
        let (role, stream) = match target {
            Target::Send(address, hwnd, _) => {
                visible(hwnd)?;
                (Role::Send, wire::connect(address)?)
            }
            Target::Receive(ip) => (
                Role::Receive,
                wire::listen(ip, &self.control, |addr, until| {
                    self.progress.lock().unwrap().stage = Stage::Listening(addr.to_string(), until);
                })?,
            ),
        };
        self.progress.lock().unwrap().stage = Stage::Connecting;
        let peer = stream.peer_addr()?.to_string();
        let mut channel = Channel::pair(stream, role, &self.control, |code, until| {
            self.progress.lock().unwrap().stage = Stage::Comparing(peer.clone(), code, until);
        })?;
        self.control.check()?;
        // Channel::pair returns only after both encrypted approvals. Only then may WinUI capture.
        self.progress.lock().unwrap().stage = Stage::Live(peer, Instant::now());
        if let Target::Send(_, hwnd, _) = target {
            self.send(&mut channel, hwnd, input)
        } else {
            loop {
                self.control.check()?;
                if let Some(frame) = channel
                    .receive()
                    .context("The sender stopped or disconnected")?
                {
                    self.progress.lock().unwrap().frame(
                        frame.image.size,
                        frame.bytes,
                        Some(frame.image.jpeg),
                    );
                }
            }
        }
    }

    fn send(&self, channel: &mut Channel, hwnd: isize, input: Receiver<ColorImage>) -> Result<()> {
        let start = Instant::now();
        let mut last_packet = start;
        let mut received = false;
        loop {
            self.control.check()?;
            visible(hwnd)?;
            match input.recv_timeout(Duration::from_millis(100)) {
                Ok(frame) => {
                    self.control.check()?;
                    visible(hwnd)?;
                    channel
                        .send_frame(frame.size, &frame.jpeg)
                        .context("The viewer stopped or disconnected")?;
                    self.progress
                        .lock()
                        .unwrap()
                        .frame(frame.size, frame.jpeg.len(), None);
                    received = true;
                    last_packet = Instant::now();
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    ensure!(
                        received || start.elapsed() < Duration::from_secs(12),
                        "No frames arrived. Restore the selected window and try again."
                    );
                    if last_packet.elapsed() >= Duration::from_secs(1) {
                        channel.heartbeat().context("The viewer disconnected")?;
                        last_packet = Instant::now();
                    }
                }
            }
        }
    }
}

struct Session {
    id: u64,
    settings: Option<Settings>,
    control: Arc<Control>,
    progress: Arc<Mutex<Progress>>,
    thread: Option<JoinHandle<Result<()>>>,
    frames: SyncSender<ColorImage>,
    submitted: u64,
}

impl Session {
    fn start(id: u64, target: Target) -> Result<Self> {
        let settings = match target {
            Target::Send(_, _, settings) => Some(settings),
            Target::Receive(_) => None,
        };
        let progress = Arc::new(Mutex::new(Progress {
            stage: Stage::Connecting,
            rates: Rates::default(),
            frames: 0,
            bytes: 0,
            last: None,
            size: [0; 2],
            jpeg: None,
        }));
        let control = Arc::new(Control::default());
        let worker = Worker {
            control: control.clone(),
            progress: progress.clone(),
        };
        let (frames, input) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("Private Mirror session".into())
            .spawn(move || worker.run(target, input))?;
        Ok(Self {
            id,
            settings,
            control,
            progress,
            thread: Some(thread),
            frames,
            submitted: 0,
        })
    }

    fn ready(&self, progress: &Progress) -> bool {
        self.settings.is_some()
            && matches!(progress.stage, Stage::Live(..))
            && self.control.approved()
            && !self.control.stopped()
            && self.submitted == progress.frames
    }

    fn submit(&mut self, request: &Value) -> Result<()> {
        let settings = self
            .settings
            .context("Only the sender can provide a frame.")?;
        let ready = {
            let progress = self
                .progress
                .lock()
                .map_err(|_| anyhow::anyhow!("Session unavailable."))?;
            self.ready(&progress)
        };
        ensure!(
            ready,
            "Both approvals and the previous frame receipt are required."
        );
        let size: [usize; 2] = serde_json::from_value(request["size"].clone())?;
        let [width, height] = settings.bounds();
        ensure!(
            size[0].max(size[1]) <= width && size[0].min(size[1]) <= height,
            "Frame exceeds the selected resolution."
        );
        let data = request["jpeg"].as_str().context("Missing frame.")?;
        ensure!(
            data.len() <= MAX_JPEG.div_ceil(3) * 4,
            "Frame too large. Try a lower resolution."
        );
        let jpeg = STANDARD.decode(data)?;
        pixels::validate(size, jpeg.len())?;
        self.frames
            .try_send(ColorImage { size, jpeg })
            .map_err(|_| anyhow::anyhow!("The session cannot accept a frame."))?;
        self.submitted += 1;
        Ok(())
    }

    fn snapshot(&self) -> Result<Value> {
        let mut p = self
            .progress
            .lock()
            .map_err(|_| anyhow::anyhow!("Session unavailable."))?;
        let elapsed = if let Stage::Live(_, start) = &p.stage {
            let elapsed = start.elapsed();
            let (frames, bytes) = (p.frames, p.bytes);
            p.rates.update(elapsed, frames, bytes);
            Some(elapsed.as_secs())
        } else {
            None
        };
        let (stage, peer, code, deadline) = match &p.stage {
            Stage::Connecting => ("Connecting", "", "", None),
            Stage::Listening(address, until) => ("Listening", address.as_str(), "", Some(*until)),
            Stage::Comparing(address, code, until) => {
                ("Comparing", address.as_str(), code.as_str(), Some(*until))
            }
            Stage::Live(address, _) => ("Live", address.as_str(), "", None),
        };
        let mut value = json!({
            "active":true, "session":self.id, "sending":self.settings.is_some(), "stage":stage,
            "peer":peer, "code":code, "approved":self.control.approved(),
            "remaining":deadline.map(|end| end.saturating_duration_since(Instant::now()).as_millis().div_ceil(1000)),
            "elapsed":elapsed, "fps":p.rates.fps, "bytesPerSecond":p.rates.bytes_per_second,
            "ready":self.ready(&p), "frames":p.frames, "bytes":p.bytes, "size":p.size,
            "age":p.last.map(|last| last.elapsed().as_secs_f64())
        });
        let image = p.jpeg.take();
        drop(p);
        if let Some(image) = image {
            value["jpeg"] = json!(STANDARD.encode(image));
        }
        Ok(value)
    }

    fn join(&mut self) -> Result<()> {
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Mirror worker stopped unexpectedly.")))?;
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.control.stop();
        let _ = self.join();
    }
}

#[derive(Default)]
pub struct Engine {
    session: Option<Session>,
    sequence: u64,
    review: Option<Review>,
}

impl Engine {
    fn review(&mut self, request: &Value) -> Result<Value> {
        ensure!(self.session.is_none(), "Stop the active session first.");
        self.review = None;
        let (target, address, settings) = if request["op"] == "review_invite" {
            let ip: Ipv4Addr = request["ip"]
                .as_str()
                .context("Choose a local address.")?
                .parse()?;
            ensure!(
                ip.is_private() || ip.is_link_local(),
                "Choose a private or link-local IPv4 address."
            );
            (Target::Receive(ip), ip.to_string(), None)
        } else {
            let address = wire::endpoint(
                request["endpoint"]
                    .as_str()
                    .context("Enter the invitation.")?,
            )?;
            ensure!(
                !address.ip().is_loopback(),
                "Choose a receiver on a trusted local network."
            );
            let hwnd = request["hwnd"]
                .as_i64()
                .context("Missing sender window.")?
                .try_into()?;
            ensure!(hwnd != 0, "Missing sender window.");
            let settings = Settings::parse(&request["settings"])?;
            (
                Target::Send(address, hwnd, settings),
                address.to_string(),
                Some(settings),
            )
        };
        self.sequence += 1;
        self.review = Some(Review {
            id: self.sequence,
            target,
            created: Instant::now(),
        });
        Ok(json!({"review":self.sequence, "address":address, "settings":settings}))
    }

    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        let op = request["op"].as_str().context("Choose a Mirror command.")?;
        match op {
            "defaults" => return defaults(),
            "save" => {
                let settings = save_choice(request, defaults())?;
                crate::store::save(
                    &crate::data_dir()?.join("picture.json"),
                    serde_json::to_vec(&settings)?,
                )?;
                return Ok(json!(true));
            }
            "addresses" => return Ok(json!(wire::addresses()?)),
            "review_share" | "review_invite" => return self.review(request),
            "discard_review" => {
                if self
                    .review
                    .as_ref()
                    .is_some_and(|review| request["review"] == review.id)
                {
                    self.review = None;
                }
                return Ok(json!(true));
            }
            "stop" => {
                self.review = None;
                self.session.take();
                return Ok(json!({"active":false}));
            }
            "invite" | "share" => {
                ensure!(self.session.is_none(), "Stop the active session first.");
                let target = self
                    .review
                    .take()
                    .context("Review the connection first.")?
                    .accept(request)?;
                match target {
                    Target::Receive(ip) => ensure!(
                        wire::addresses()?.contains(&ip),
                        "Choose a current private adapter address."
                    ),
                    Target::Send(_, hwnd, _) => visible(hwnd)?,
                }
                self.session = Some(Session::start(self.sequence, target)?);
            }
            "approve" | "frame" => {
                let session = self.session.as_mut().context("No current connection.")?;
                ensure!(
                    request["session"].as_u64() == Some(session.id),
                    "This session has ended."
                );
                if op == "approve" {
                    ensure!(
                        request["confirmed"] == true,
                        "Compare all six groups before approving."
                    );
                    let code = request["code"]
                        .as_str()
                        .context("Missing code comparison.")?;
                    let progress = session
                        .progress
                        .lock()
                        .map_err(|_| anyhow::anyhow!("Session unavailable."))?;
                    progress.stage.approve(&session.control, code)?;
                } else {
                    session.submit(request)?;
                }
            }
            "state" => {}
            _ => bail!("Unknown Mirror command."),
        }
        if self
            .session
            .as_ref()
            .and_then(|s| s.thread.as_ref())
            .is_some_and(JoinHandle::is_finished)
            && let Some(mut ended) = self.session.take()
        {
            ended.join()?;
        }
        match &self.session {
            Some(session) => session.snapshot(),
            None => Ok(json!({"active":false})),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_requires_the_current_code_and_unexpired_comparison() {
        let control = Control::default();
        let code = "0011 2233 4455 6677 8899 AABB";
        assert!(Stage::Connecting.approve(&control, code).is_err());
        let expired = Stage::Comparing("peer".into(), code.into(), Instant::now());
        assert!(expired.approve(&control, code).is_err());
        let current = Stage::Comparing(
            "peer".into(),
            code.into(),
            Instant::now() + Duration::from_secs(60),
        );
        assert!(current.approve(&control, "different").is_err());
        assert!(!control.approved());
        current.approve(&control, code).unwrap();
        assert!(current.approve(&control, code).is_err());
    }

    #[test]
    fn idle_engine_cannot_share_without_invitation_and_consent() {
        let mut engine = Engine::default();
        for request in [
            json!({"op":"invite"}),
            json!({"op":"share"}),
            json!({"op":"share","confirmed":true,"endpoint":"example.invalid:3010"}),
            json!({"op":"approve","confirmed":true}),
            json!({"op":"frame"}),
        ] {
            assert!(engine.handle(&request).is_err());
            assert!(engine.session.is_none());
        }
    }

    #[test]
    fn only_nonidentifying_bounded_picture_options_are_accepted() {
        let mut value = json!({"quality":"Sharp","fps":30,"cursor":false});
        assert_eq!(Settings::parse(&value).unwrap().bounds(), [1920, 1080]);
        value["source"] = json!("private window");
        assert!(Settings::parse(&value).is_err());
        assert!(Settings::parse(&json!({"quality":"Sharp","fps":0,"cursor":false})).is_err());
    }

    #[test]
    fn saving_needs_current_defaults_or_confirmed_repair() {
        let original = json!({"quality":"Balanced","fps":15,"cursor":true});
        let new = json!({"quality":"Sharp","fps":10,"cursor":false});
        let mut request = json!({"original":original,"settings":new});
        assert!(save_choice(&request, Ok(original.clone())).is_ok());
        assert!(save_choice(&request, Ok(new)).is_err());
        let unreadable = || Err(anyhow::anyhow!("Unreadable defaults"));
        assert!(save_choice(&request, unreadable()).is_err());
        request["replaceUnreadable"] = json!(true);
        assert!(save_choice(&request, unreadable()).is_ok());
        assert!(save_choice(&request, Ok(original)).is_err());
    }

    #[test]
    fn reviewing_validates_local_targets_and_binds_each_one_use_consent_without_connecting() {
        let mut engine = Engine::default();
        let mut request = json!({"op":"review_share","endpoint":"example.invalid:4000",
            "hwnd":1,"settings":{"quality":"Balanced","fps":15,"cursor":true}});
        for invalid in ["example.invalid:4000", "127.0.0.1:1000", "192.0.2.2:4000"] {
            request["endpoint"] = json!(invalid);
            assert!(engine.handle(&request).is_err());
        }
        request["endpoint"] = json!(" 192.168.1.7:4000 ");
        let review = engine.handle(&request).unwrap();
        assert_eq!(review["address"], "192.168.1.7:4000");
        let confirm = json!({"op":"share","review":review["review"],"confirmed":true});
        let invite = engine
            .handle(&json!({"op":"review_invite","ip":"192.168.1.7"}))
            .unwrap();
        assert!(engine.handle(&confirm).is_err());
        assert!(
            engine
                .handle(&json!({"op":"invite","review":invite["review"],"confirmed":true}))
                .is_err()
        );
        let review = engine.handle(&request).unwrap();
        engine
            .handle(&json!({"op":"discard_review","review":review["review"]}))
            .unwrap();
        assert!(
            engine
                .handle(&json!({"op":"share","review":review["review"],"confirmed":true}))
                .is_err()
        );
        let review = engine.handle(&request).unwrap();
        assert!(matches!(
            engine
                .review
                .take()
                .unwrap()
                .accept(&json!({"op":"share","review":review["review"],"confirmed":true}))
                .unwrap(),
            Target::Send(_, 1, _)
        ));
        assert!(engine.session.is_none());
    }

    #[test]
    fn live_rates_measure_picture_payload_and_fall_to_zero_on_a_static_source() {
        let mut rates = Rates::default();
        rates.update(Duration::from_secs(2), 30, 240_000);
        assert_eq!(rates.fps, 15.);
        assert_eq!(rates.bytes_per_second, 120_000);
        rates.update(Duration::from_millis(2050), 31, 245_000);
        assert_eq!(rates.fps, 15.);
        rates.update(Duration::from_secs(4), 32, 250_000);
        assert_eq!(rates.fps, 1.);
        assert_eq!(rates.bytes_per_second, 5000);
        rates.update(Duration::from_secs(5), 32, 250_000);
        assert_eq!(rates.fps, 0.);
        assert_eq!(rates.bytes_per_second, 0);
    }

    #[test]
    fn sender_needs_a_live_session_and_only_queues_one_frame() {
        let (frames, input) = mpsc::sync_channel(1);
        let mut session = Session {
            id: 1,
            settings: Some(Settings {
                quality: Quality::Economy,
                fps: 15,
                cursor: true,
            }),
            control: Arc::new(Control::default()),
            progress: Arc::new(Mutex::new(Progress {
                stage: Stage::Connecting,
                rates: Rates::default(),
                frames: 0,
                bytes: 0,
                last: None,
                size: [0; 2],
                jpeg: None,
            })),
            thread: None,
            frames,
            submitted: 0,
        };
        let small = json!({"size":[540,960], "jpeg":STANDARD.encode([0xff, 0xd8, 0xff, 0xd9])});
        session.control.approve();
        assert!(session.submit(&small).is_err());
        session.progress.lock().unwrap().stage = Stage::Live("peer".into(), Instant::now());
        let mut oversized = small.clone();
        oversized["size"] = json!([541, 960]);
        assert!(session.submit(&oversized).is_err());
        session.submit(&small).unwrap();
        assert_eq!(input.try_recv().unwrap().size, [540, 960]);
        assert!(session.submit(&small).is_err());
        session.progress.lock().unwrap().frame([540, 960], 4, None);
        session.submit(&small).unwrap();
    }
}
