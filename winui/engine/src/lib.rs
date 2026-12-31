pub mod pixels;

// The classic protocol names one UI type: its decoded frame. Substitute a
// checked in-memory JPEG so the same protocol and tests run without a GUI.
extern crate self as pulse_ui;
pub use pixels as egui;

#[path = r"..\..\..\src"]
mod upstream {
    pub mod wire;
}
pub use upstream::wire;
