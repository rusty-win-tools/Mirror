#![windows_subsystem = "windows"]

mod display;
mod pixels;
mod session;
mod wgc;
mod wire;

use anyhow::{Result, ensure};
use display::{Display, Scale};
use pixels::Quality;
use pulse_ui::{self as p, Shell, eframe, egui::*, native};
use serde::{Deserialize, Serialize};
use session::{Request, Session, Stage};
use std::{
    fs, io,
    net::Ipv4Addr,
    path::Path,
    task::Poll,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::HWND,
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{PCWSTR, w},
};
use wire::Role;

const PAGES: [(&str, &str); 3] = [
    ("\u{e724}", "Share"),
    ("\u{e7f4}", "Receive"),
    ("\u{ec15}", "Wireless display"),
];

fn main() {
    let _ui = match wgc::Apartment::ui() {
        Ok(apartment) => apartment,
        Err(e) => return native::message("Mirror", &format!("Cannot start Windows Runtime: {e}")),
    };
    p::run("Mirror", Mirror::new);
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Settings {
    quality: Quality,
    fps: u8,
    cursor: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            quality: Quality::Balanced,
            fps: 15,
            cursor: true,
        }
    }
}

impl Settings {
    fn load(dir: &Path) -> Result<Self> {
        let bytes = match fs::read(dir.join("picture.json")) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let settings: Self = serde_json::from_slice(&bytes)?;
        ensure!((5..=30).contains(&settings.fps), "Invalid frame rate.");
        Ok(settings)
    }
}

struct Mirror {
    shell: Shell,
    hwnd: isize,
    page: usize,
    settings: Settings,
    picker: Option<wgc::Picker>,
    source: Option<wgc::Source>,
    destination: String,
    adapters: Option<JoinHandle<io::Result<Vec<Ipv4Addr>>>>,
    ips: Vec<Ipv4Addr>,
    selected: Option<Ipv4Addr>,
    checked: bool,
    session: Option<Session>,
    screen: Display,
    mode: Scale,
    preview: bool,
    fullscreen: bool,
    title: String,
    issue: Option<String>,
}

impl Mirror {
    fn new(cc: &eframe::CreationContext<'_>, shell: Shell) -> Self {
        let mut issue = None;
        let settings = Settings::load(&shell.dir).unwrap_or_else(|e| {
            issue = Some(format!("Using default picture settings: {e}"));
            Settings::default()
        });
        Self {
            shell,
            hwnd: native::window(cc),
            page: 0,
            settings,
            picker: None,
            source: None,
            destination: String::new(),
            adapters: None,
            ips: Vec::new(),
            selected: None,
            checked: false,
            session: None,
            screen: Display::default(),
            mode: Scale::Fit,
            preview: true,
            fullscreen: false,
            title: String::new(),
            issue,
        }
    }

    fn refresh(&mut self) {
        if self.adapters.is_none() {
            self.checked = true;
            match thread::Builder::new()
                .name("Local adapters".into())
                .spawn(wire::addresses)
            {
                Ok(worker) => self.adapters = Some(worker),
                Err(e) => self.issue = Some(format!("Cannot list adapters: {e}")),
            }
        }
    }

    fn start(&mut self, ctx: &Context, request: Request) {
        if self.session.is_some() || self.picker.is_some() {
            return;
        }
        self.issue = None;
        match Session::begin(ctx, self.hwnd, request) {
            Ok(session) => {
                self.source = None;
                self.session = Some(session);
                ctx.request_repaint();
            }
            Err(e) => self.issue = Some(format!("Cannot start the session: {e}")),
        }
    }

    fn set_fullscreen(&mut self, ctx: &Context, enabled: bool) {
        if self.fullscreen != enabled {
            self.fullscreen = enabled;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(enabled));
        }
    }

    fn events(&mut self, ctx: &Context) {
        if let Some(picker) = &self.picker {
            match picker.poll() {
                Ok(Poll::Pending) => ctx.request_repaint_after(Duration::from_millis(60)),
                result => {
                    self.picker = None;
                    match result {
                        Ok(Poll::Ready(source)) => self.source = source,
                        Err(e) => self.issue = Some(format!("Cannot select the source: {e:#}")),
                        _ => {}
                    }
                }
            }
        }
        if let Some(worker) = &self.adapters {
            if worker.is_finished() {
                let result = self
                    .adapters
                    .take()
                    .unwrap()
                    .join()
                    .unwrap_or_else(|_| Err(io::Error::other("Adapter worker stopped.")));
                self.ips = result.unwrap_or_else(|e| {
                    self.issue = Some(format!("Cannot read local addresses: {e}"));
                    vec![]
                });
                self.selected = self
                    .selected
                    .filter(|ip| self.ips.contains(ip))
                    .or_else(|| self.ips.first().copied());
            } else {
                ctx.request_repaint_after(Duration::from_millis(80));
            }
        }
        let Some(session) = &mut self.session else {
            return;
        };
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::ALT, Key::X))
            || ctx.input(|i| i.viewport().close_requested())
        {
            session.control.stop();
        }
        if let Some(result) = session.poll(ctx) {
            self.session = None;
            self.screen = Display::default();
            self.set_fullscreen(ctx, false);
            self.title.clear();
            ctx.send_viewport_cmd(ViewportCommand::Title("Rusty Mirror".into()));
            match result {
                Ok(()) => self
                    .shell
                    .notice("Session stopped. Nothing is being shared."),
                Err(e)
                    if e.downcast_ref::<io::Error>().is_some_and(|io| {
                        matches!(
                            io.kind(),
                            io::ErrorKind::UnexpectedEof
                                | io::ErrorKind::ConnectionReset
                                | io::ErrorKind::ConnectionAborted
                                | io::ErrorKind::BrokenPipe
                        )
                    }) =>
                {
                    self.shell
                        .notice("The other device stopped or disconnected.")
                }
                Err(e) => self.issue = Some(format!("{e:#}")),
            }
            return;
        }
        let sharing = session.role == Role::Send;
        let live = matches!(session.stage, Stage::Live(..));
        let status = if session.control.stopped() {
            self.screen = Display::default();
            "Stopping"
        } else if live {
            if let Some(image) = session.pictures.take() {
                self.screen.update(ctx, image);
            }
            if sharing { "Sharing" } else { "Receiving" }
        } else if matches!(session.stage, Stage::Listening(..)) {
            "Listening"
        } else {
            "Pairing"
        };
        if self.title != status {
            self.title = status.into();
            ctx.send_viewport_cmd(ViewportCommand::Title(format!("{status}  •  Rusty Mirror")));
        }
        if self.fullscreen && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.set_fullscreen(ctx, false);
        } else if live && !sharing && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F11)) {
            self.page = 1;
            self.set_fullscreen(ctx, !self.fullscreen);
        }
    }

    fn share(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        p::header(ui, "Share a screen", |ui| p::badge(ui, t, "Video only"));
        p::panel(ui, t, |ui| {
            ui.horizontal(|ui| {
                ui.label(p::section("1   Source"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            self.picker.is_none(),
                            Button::new("Choose window or display"),
                        )
                        .clicked()
                    {
                        self.issue = None;
                        self.source = None;
                        match wgc::Picker::open(self.hwnd) {
                            Ok(picker) => {
                                self.picker = Some(picker);
                                ui.ctx().request_repaint();
                            }
                            Err(e) => {
                                self.issue =
                                    Some(format!("Windows capture picker unavailable: {e:#}"))
                            }
                        }
                    }
                });
            });
            if let Some(source) = &self.source {
                let clear = ui
                    .horizontal(|ui| {
                        let clicked = ui.small_button("Clear").clicked();
                        ui.add(Label::new(RichText::new(&source.name).color(t.accent)).truncate())
                            .on_hover_text(&source.name);
                        clicked
                    })
                    .inner;
                if clear {
                    self.source = None;
                }
            } else if self.picker.is_some() {
                ui.label("Choose in the Windows picker or cancel to return.");
            } else {
                ui.label(p::small(t, "Select one window for privacy. A whole display can include notifications and this window."));
            }
        });
        p::panel(ui, t, |ui| {
            ui.horizontal(|ui| {
                ui.label(p::section("2   Picture"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Save defaults").clicked() {
                        let save = serde_json::to_vec(&self.settings)
                            .map_err(io::Error::other)
                            .and_then(|b| p::save(&self.shell.dir.join("picture.json"), b));
                        match save {
                            Ok(()) => self.shell.notice("Picture defaults saved locally."),
                            Err(e) => self.issue = Some(format!("Could not save defaults: {e}")),
                        }
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                for quality in [Quality::Economy, Quality::Balanced, Quality::Sharp] {
                    ui.selectable_value(&mut self.settings.quality, quality, quality.label());
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.add(Slider::new(&mut self.settings.fps, 5..=30).text("fps limit"));
                ui.add_space(12.);
                ui.checkbox(&mut self.settings.cursor, "Include cursor");
            });
        });
        p::panel(ui, t, |ui| {
            ui.label(p::section("3   Receiver"));
            ui.label(p::small(t, "On a trusted PC, open Receive and create an invitation. Enter its address and port here."));
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.destination)
                        .hint_text("192.168.1.24:51327")
                        .char_limit(40)
                        .desired_width(255.)
                        .margin(Margin::symmetric(10, 8)),
                );
                let can_start = self.source.is_some() && !self.destination.trim().is_empty();
                ui.add_enabled_ui(can_start, |ui| {
                    if p::primary(ui, t, "Connect to compare codes").clicked() {
                        match wire::endpoint(&self.destination) {
                            Ok(addr) => {
                                let source = self.source.take().unwrap();
                                self.start(ui.ctx(), Request::Send(addr, source, self.settings));
                            }
                            Err(e) => self.issue = Some(e.to_string()),
                        }
                    }
                });
            });
            ui.label(p::small(t, "Capture starts only after both screens approve. Minimizing this sender stops sharing."));
        });
    }

    fn receive(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        if !self.checked {
            self.refresh();
        }
        p::header(ui, "Receive a screen", |ui| p::badge(ui, t, "One sender"));
        p::panel(ui, t, |ui| {
            ui.label(p::section("Local network"));
            ui.label(p::small(t, "Choose the address on the network you share with the sender. Only this address will listen."));
            ui.horizontal_wrapped(|ui| {
                if self.adapters.is_some() {
                    ui.spinner();
                    ui.label("Reading local adapters…");
                } else {
                    if let Some(selected) = self.selected {
                        ComboBox::from_id_salt("local-ip")
                            .selected_text(selected.to_string())
                            .show_ui(ui, |ui| {
                                for ip in &self.ips {
                                    ui.selectable_value(
                                        &mut self.selected,
                                        Some(*ip),
                                        ip.to_string(),
                                    );
                                }
                            });
                    } else {
                        ui.label("No private IPv4 address. Connect to a trusted LAN.");
                    }
                    if ui.button("Refresh").clicked() {
                        self.refresh();
                    }
                    if let Some(ip) = self.selected
                        && self.adapters.is_none()
                        && p::primary(ui, t, "Create invitation").clicked()
                    {
                        self.start(ui.ctx(), Request::Receive(ip));
                    }
                }
            });
            ui.label(p::small(t, "A single-use invitation expires in two minutes. No announcements, scanning or firewall changes."));
        });
        p::panel(ui, t, |ui| {
            ui.label(p::section("Viewer"));
            ui.horizontal(|ui| self.mode.choices(ui));
            ui.label(p::small(t, "Fit shows everything. Fill crops to the window. 1:1 shows actual pixels. Use F11 or double-click to go fullscreen."));
        });
        p::panel(ui, t, |ui| {
            ui.label(p::section("Before you approve"));
            ui.label("Verify the connection with the person sharing. Compare every group of the code on both devices. If anything differs, stop.");
            ui.label(p::small(t, "Only a picture is received. Mirror does not send input back, save frames or remember devices."));
        });
    }

    fn windows(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        p::header(ui, "Wireless display", |ui| p::badge(ui, t, "Windows"));
        for (title, hint, action, uri) in [
            (
                "Cast to a TV or display",
                "Press Win+K and choose a Miracast display. Confirm the connection there. Open Win+K again to disconnect.",
                "Open Cast",
                w!("ms-settings-connectabledevices:devicediscovery"),
            ),
            (
                "Choose a projection mode",
                "After connecting, press Win+P to duplicate or extend. Arrange displays and choose resolution in Settings.",
                "Display settings",
                w!("ms-settings:display"),
            ),
            (
                "Use this PC as a display",
                "Open Projecting to this PC. If supported, install the optional Wireless Display feature in Windows and launch its app. Require approval for each request.",
                "Projection settings",
                w!("ms-settings:project"),
            ),
        ] {
            p::panel(ui, t, |ui| {
                ui.label(p::section(title));
                ui.label(hint);
                if ui.button(action).clicked() {
                    let result = unsafe {
                        ShellExecuteW(
                            Some(HWND(self.hwnd as _)),
                            w!("open"),
                            uri,
                            PCWSTR::null(),
                            PCWSTR::null(),
                            SW_SHOWNORMAL,
                        )
                    };
                    if result.0 as isize <= 32 {
                        self.issue = Some("The Windows shortcut is unavailable. Try Win+K, Win+P or Settings > System.".into());
                    }
                }
            });
        }
        ui.label(p::small(t, "Windows handles these connections separately. Mirror’s Stop only ends a Mirror session. Cast availability depends on hardware, drivers and Windows version."));
    }

    fn status(&mut self, ctx: &Context) {
        let Some(session) = &self.session else { return };
        let t = self.shell.t;
        let page = usize::from(session.role == Role::Receive);
        let mut exit = false;
        TopBottomPanel::top("session-control")
            .frame(
                Frame::NONE
                    .fill(t.panel)
                    .inner_margin(Margin::symmetric(16, 8)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    p::badge(ui, t, &self.title);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let stop = Button::new(
                            RichText::new("Stop")
                                .color(t.contrast)
                                .font(p::bold(p::BODY)),
                        )
                        .fill(t.danger);
                        if ui.add(stop).clicked() {
                            session.control.stop();
                            self.screen = Display::default();
                        }
                        if self.fullscreen {
                            exit = ui.button("Exit fullscreen   Esc").clicked();
                            self.mode.choices(ui);
                        } else if self.page != page && ui.button("View session").clicked() {
                            self.page = page;
                        }
                        if !self.fullscreen {
                            let shortcut = if session.hotkey.is_some() {
                                "Ctrl+Alt+X anywhere"
                            } else {
                                "Ctrl+Alt+X in Mirror"
                            };
                            ui.label(p::small(t, shortcut));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(Label::new(&session.name).truncate())
                                    .on_hover_text(&session.name);
                            });
                        }
                    });
                });
            });
        if exit {
            self.set_fullscreen(ctx, false);
        }
    }

    fn active(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let session = self.session.as_ref().unwrap();
        let sending = session.role == Role::Send;
        if session.control.stopped() {
            ui.spinner();
            ui.label("Closing session…");
            return;
        }
        match &session.stage {
            Stage::Connecting => {
                p::empty(
                    ui,
                    t,
                    "\u{e72e}",
                    "Opening a secure connection",
                    "No screen content is being captured or sent.",
                );
                ui.spinner();
            }
            Stage::Listening(addr, deadline) => {
                p::header(ui, "Invite a sender", |ui| countdown(ui, t, *deadline));
                p::panel(ui, t, |ui| {
                    ui.label("On the other PC, open Share and choose the window or display.");
                    ui.label(p::small(t, "Enter this invitation address on the sender"));
                    ui.label(
                        RichText::new(addr.to_string())
                            .monospace()
                            .size(28.)
                            .color(t.accent),
                    );
                    ui.label(
                        "Next, check the code on both screens. Approve only the sender you expect.",
                    );
                });
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(p::small(
                        t,
                        "Waiting for one connection. Stop to withdraw the invitation.",
                    ));
                });
            }
            Stage::Comparing(peer, code, deadline) => {
                p::header(ui, "Compare both screens", |ui| countdown(ui, t, *deadline));
                p::panel(ui, t, |ui| {
                    p::property(
                        ui,
                        t,
                        if sending { "Receiver" } else { "Sender" },
                        &peer.to_string(),
                    );
                    if sending {
                        p::property(ui, t, "You will share", &session.name);
                    }
                    ui.label(RichText::new(code).monospace().size(25.).color(t.accent));
                    ui.label("Verify all six groups in person or by a trusted call. Stop if any group differs or you do not recognize the device.");
                    if session.control.approved() {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Waiting for the other person to approve…");
                        });
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            let action = if sending {
                                "Codes match · Start sharing"
                            } else {
                                "Codes match · Accept screen"
                            };
                            if p::primary(ui, t, action).clicked() {
                                session.control.approve();
                            }
                            if ui.button("Decline").clicked() {
                                session.control.stop();
                            }
                        });
                    }
                });
                ui.label(p::small(
                    t,
                    "The sender’s capture indicator stays on. Either side can stop at any time.",
                ));
            }
            Stage::Live(peer, start) => {
                let mode = if sending { Scale::Fit } else { self.mode };
                let mut toggle = false;
                if !self.fullscreen {
                    ui.horizontal(|ui| {
                        ui.label(p::section(if sending { "Sharing" } else { "Live screen" }));
                        ui.label(p::small(t, peer.to_string()));
                        if !sending {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                toggle = ui.button("Fullscreen   F11").clicked();
                                self.mode.choices(ui);
                            });
                        } else {
                            ui.checkbox(&mut self.preview, "Preview");
                            ui.label(p::small(t, "Minimizing Mirror stops sharing."));
                        }
                    });
                    self.screen.stats(ui, t, *start);
                }
                if sending && !self.preview {
                    p::empty(
                        ui,
                        t,
                        "\u{e724}",
                        "Your screen is still being shared",
                        "Only the local preview is off. Choose Stop to end the session.",
                    );
                } else {
                    let clicked = self.screen.paint(ui, mode).double_clicked();
                    if !sending && (toggle || clicked) {
                        self.set_fullscreen(ui.ctx(), !self.fullscreen);
                    }
                }
            }
        }
    }
}

fn countdown(ui: &mut Ui, t: p::Palette, deadline: Instant) {
    let secs = deadline.saturating_duration_since(Instant::now()).as_secs();
    p::badge(ui, t, &format!("{}:{:02} left", secs / 60, secs % 60));
}

impl eframe::App for Mirror {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.events(ctx);
        if !self.fullscreen {
            self.shell
                .nav(ctx, &mut self.page, &PAGES, "Ctrl+B   Sidebar");
        }
        self.status(ctx);
        let t = self.shell.t;
        let panel = if self.fullscreen {
            CentralPanel::default().frame(Frame::NONE.fill(Color32::BLACK))
        } else {
            p::body(t)
        };
        panel.show(ctx, |ui| {
            if let Some(message) = &self.issue {
                let mut dismiss = false;
                ui.horizontal(|ui| {
                    dismiss = ui.small_button("Dismiss").clicked();
                    ui.colored_label(t.danger, message);
                });
                if dismiss {
                    self.issue = None;
                }
            }
            if self
                .session
                .as_ref()
                .is_some_and(|s| self.page == usize::from(s.role == Role::Receive))
            {
                self.active(ui);
            } else {
                ScrollArea::vertical()
                    .id_salt(("page", self.page))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if self.page == 2 {
                            self.windows(ui);
                        } else if self.session.is_some() {
                            p::empty(
                                ui,
                                t,
                                "\u{e7f4}",
                                "One session at a time",
                                "Choose View session or stop it before starting a new one.",
                            );
                        } else if self.page == 0 {
                            self.share(ui);
                        } else {
                            self.receive(ui);
                        }
                    });
            }
        });
        self.shell.finish(ctx);
    }
}
