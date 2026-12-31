use crate::{
    Settings, pixels, wgc,
    wire::{self, Channel, Control, Picture, Role},
};
use anyhow::{Context as _, Result, ensure};
use pulse_ui::{Latest, egui::Context, native};
use std::{
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{IsIconic, IsWindowVisible},
};

pub enum Request {
    Send(SocketAddrV4, wgc::Source, Settings),
    Receive(Ipv4Addr),
}

#[derive(Clone)]
pub enum Stage {
    Connecting,
    Listening(SocketAddr, Instant),
    Comparing(SocketAddr, String, Instant),
    Live(SocketAddr, Instant),
}

pub struct Snapshot {
    pub image: pulse_ui::egui::ColorImage,
    pub size: [usize; 2],
    pub frames: u64,
    pub bytes: u64,
    pub received: Instant,
}

struct Updates {
    control: Arc<Control>,
    progress: Arc<Latest<Stage>>,
    pictures: Arc<Latest<Snapshot>>,
}

impl Drop for Updates {
    fn drop(&mut self) {
        // Don't wait for a minimized window to poll the worker before notifying its peer.
        self.control.disconnect();
    }
}

pub struct Session {
    pub role: Role,
    pub name: String,
    pub stage: Stage,
    pub control: Arc<Control>,
    pub pictures: Arc<Latest<Snapshot>>,
    pub hotkey: Option<native::Hotkey>,
    progress: Arc<Latest<Stage>>,
    thread: Option<JoinHandle<Result<()>>>,
}

impl Session {
    pub fn begin(ctx: &Context, hwnd: isize, request: Request) -> Result<Self> {
        let (role, name) = match &request {
            Request::Receive(_) => (Role::Receive, "Incoming screen".into()),
            Request::Send(_, source, _) => (Role::Send, source.name.clone()),
        };
        let progress = Latest::new(ctx);
        let pictures = Latest::new(ctx);
        let control = Arc::new(Control::default());
        let updates = Updates {
            control: control.clone(),
            progress: progress.clone(),
            pictures: pictures.clone(),
        };
        let worker = thread::Builder::new()
            .name("Mirror session".into())
            .spawn(move || updates.run(request, role, hwnd))?;
        let hotkey = native::Hotkey::register(
            ctx,
            hwnd,
            native::MOD_CONTROL | native::MOD_ALT,
            u32::from(b'X'),
        )
        .ok();
        Ok(Self {
            role,
            name,
            progress,
            pictures,
            control,
            hotkey,
            thread: Some(worker),
            stage: Stage::Connecting,
        })
    }

    pub fn poll(&mut self, ctx: &Context) -> Option<Result<()>> {
        if self.hotkey.as_ref().is_some_and(|key| key.take().is_some()) {
            self.control.stop();
        }
        if let Some(stage) = self.progress.take() {
            self.stage = stage;
        }
        if self
            .thread
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
        {
            let result = self.thread.take()?.join().unwrap_or_else(|_| {
                Err(anyhow::anyhow!("The session worker stopped unexpectedly."))
            });
            return Some(if self.control.stopped() {
                Ok(())
            } else {
                result
            });
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        None
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.control.stop();
    }
}

impl Updates {
    fn run(self, request: Request, role: Role, hwnd: isize) -> Result<()> {
        let _apartment = wgc::Apartment::enter()?;
        self.control.check()?;
        let stream = match &request {
            Request::Send(addr, ..) => wire::connect(*addr)?,
            Request::Receive(ip) => wire::listen(*ip, &self.control, |addr, until| {
                self.progress.post(Stage::Listening(addr, until));
            })?,
        };
        self.progress.post(Stage::Connecting);
        let peer = stream.peer_addr()?;
        let mut link = Channel::pair(stream, role, &self.control, |code, until| {
            self.progress.post(Stage::Comparing(peer, code, until));
        })?;
        self.control.check()?;
        self.progress.post(Stage::Live(peer, Instant::now()));
        match request {
            Request::Send(_, source, settings) => self.share(&mut link, hwnd, source, settings),
            Request::Receive(_) => self.view(&mut link),
        }
    }

    fn view(&self, link: &mut Channel) -> Result<()> {
        let (mut frames, mut bytes) = (0, 0);
        loop {
            self.control.check()?;
            if let Some(Picture { image, bytes: len }) = link
                .receive()
                .context("Sharing ended or the connection was lost")?
            {
                frames += 1;
                bytes += len as u64;
                self.pictures.post(Snapshot {
                    size: image.size,
                    image,
                    frames,
                    bytes,
                    received: Instant::now(),
                });
            }
        }
    }

    fn share(
        &self,
        link: &mut Channel,
        hwnd: isize,
        source: wgc::Source,
        settings: Settings,
    ) -> Result<()> {
        let visible = || -> Result<()> {
            self.control.check()?;
            let window = HWND(hwnd as _);
            ensure!(
                unsafe { IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() },
                "Sharing stopped because the Mirror sender was hidden or minimized."
            );
            Ok(())
        };
        let encoder = pixels::Encoder::new().context("Windows JPEG encoder unavailable")?;
        visible()?;
        let mut capture = wgc::Stream::start(source, &settings)
            .context("Cannot start Windows Graphics Capture")?;
        let interval = Duration::from_secs_f64(1. / f64::from(settings.fps));
        let started = Instant::now();
        let mut last_packet = started;
        let (mut frames, mut bytes) = (0, 0);
        loop {
            visible()?;
            let tick = Instant::now();
            if let Some(bgr) = capture.poll()? {
                let size = capture.canvas;
                let jpeg = encoder.encode(size, &bgr, settings.quality)?;
                visible()?;
                link.send_frame(size, &jpeg)
                    .context("Viewing ended or the connection was lost")?;
                frames += 1;
                bytes += jpeg.len() as u64;
                last_packet = Instant::now();
                self.pictures.post(Snapshot {
                    image: pixels::preview(&bgr, size),
                    size,
                    frames,
                    bytes,
                    received: last_packet,
                });
            } else {
                ensure!(
                    frames != 0 || started.elapsed() < Duration::from_secs(12),
                    "No frames arrived. Restore the chosen window or select a different source."
                );
                if last_packet.elapsed() >= Duration::from_secs(1) {
                    link.heartbeat().context("Receiver disconnected")?;
                    last_packet = Instant::now();
                }
            }
            thread::sleep(interval.saturating_sub(tick.elapsed()));
        }
    }
}
