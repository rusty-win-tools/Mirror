use crate::{Settings, pixels};
use anyhow::{Context, Result, ensure};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
};
use windows::{
    Foundation::{TimeSpan, TypedEventHandler},
    Graphics::{
        Capture::{
            Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCapturePicker,
            GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::{HMODULE, HWND},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::*,
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                IDXGIDevice,
            },
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            RO_INIT_MULTITHREADED, RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
        },
        UI::Shell::IInitializeWithWindow,
    },
    core::Interface,
};
use windows_future::{AsyncStatus, IAsyncOperation};

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

pub struct Apartment;

impl Apartment {
    pub fn ui() -> Result<Self> {
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
        Ok(Self)
    }

    pub fn enter() -> Result<Self> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}

pub struct Source {
    pub name: String,
    item: GraphicsCaptureItem,
}

pub struct Picker {
    _picker: GraphicsCapturePicker,
    operation: IAsyncOperation<GraphicsCaptureItem>,
}

impl Picker {
    pub fn open(owner: isize) -> Result<Self> {
        ensure!(owner != 0, "The app window is not ready.");
        ensure!(
            GraphicsCaptureSession::IsSupported()?,
            "Windows Graphics Capture is unavailable on this PC."
        );
        let picker = GraphicsCapturePicker::new()?;
        let interop: IInitializeWithWindow = picker.cast()?;
        unsafe { interop.Initialize(HWND(owner as _))? };
        let operation = picker.PickSingleItemAsync()?;
        Ok(Self {
            _picker: picker,
            operation,
        })
    }

    pub fn poll(&self) -> Result<Poll<Option<Source>>> {
        match self.operation.Status()? {
            AsyncStatus::Started => return Ok(Poll::Pending),
            AsyncStatus::Canceled => return Ok(Poll::Ready(None)),
            _ => {}
        }
        let item = match self.operation.GetResults() {
            Ok(item) => item,
            // Cancelling the Windows picker can also return a null item with S_OK.
            Err(error) if error.code().is_ok() => return Ok(Poll::Ready(None)),
            Err(error) => return Err(error.into()),
        };
        dimensions(item.Size()?)?;
        let name = item.DisplayName()?.to_string_lossy();
        Ok(Poll::Ready(Some(Source { name, item })))
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        let _ = self.operation.Cancel();
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}

struct Device {
    native: ID3D11Device,
    context: ID3D11DeviceContext,
    winrt: IDirect3DDevice,
    staging: Option<ID3D11Texture2D>,
}

fn desc([w, h]: [usize; 2]) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: w as u32,
        Height: h as u32,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    }
}

impl Device {
    fn new() -> Result<Self> {
        let (mut device, mut context) = (None, None);
        let mut create = |driver| unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        create(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| create(D3D_DRIVER_TYPE_WARP))?;
        let native = device.context("D3D11 device unavailable")?;
        let dxgi: IDXGIDevice = native.cast()?;
        let winrt = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
        Ok(Self {
            native,
            context: context.context("D3D11 context unavailable")?,
            winrt,
            staging: None,
        })
    }

    fn read(
        &mut self,
        texture: &ID3D11Texture2D,
        size: [usize; 2],
        canvas: [usize; 2],
    ) -> Result<Vec<u8>> {
        let [w, h] = size;
        let mut src = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut src) };
        ensure!(
            src.Width as usize >= w
                && src.Height as usize >= h
                && src.Format == DXGI_FORMAT_B8G8R8A8_UNORM
                && src.SampleDesc.Count == 1,
            "Unexpected capture surface; restart capture."
        );
        if self.staging.is_none() {
            let dest = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..desc(size)
            };
            unsafe {
                self.native
                    .CreateTexture2D(&dest, None, Some(&mut self.staging))?
            };
        }
        let dest = self
            .staging
            .as_ref()
            .context("No capture texture available")?;
        let region = D3D11_BOX {
            right: w as u32,
            bottom: h as u32,
            back: 1,
            ..Default::default()
        };
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .CopySubresourceRegion(dest, 0, 0, 0, 0, texture, 0, Some(&region));
            self.context
                .Map(dest, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            if map.pData.is_null() || (map.RowPitch as usize) < w * 4 {
                self.context.Unmap(dest, 0);
                anyhow::bail!("Invalid GPU row pitch.");
            }
            let bgr = pixels::fit(size, canvas, |y| {
                let start = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                std::slice::from_raw_parts(start.cast::<[u8; 4]>(), w)
            });
            self.context.Unmap(dest, 0);
            Ok(bgr)
        }
    }
}

fn dimensions(size: SizeInt32) -> Result<[usize; 2]> {
    let (w, h) = (size.Width, size.Height);
    ensure!(
        (1..=8192).contains(&w) && (1..=8192).contains(&h) && w * h <= 14_000_000,
        "Restore the window or choose a smaller source (maximum 14 MP, 8192 px per side)."
    );
    Ok([w as usize, h as usize])
}

pub struct Stream {
    gpu: Device,
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: i64,
    closed: Arc<AtomicBool>,
    quality: pixels::Quality,
    input: [usize; 2],
    pub canvas: [usize; 2],
}

impl Stream {
    pub fn start(source: Source, settings: &Settings) -> Result<Self> {
        ensure!(
            GraphicsCaptureSession::IsSupported()?,
            "Windows Graphics Capture is unavailable on this PC."
        );
        let gpu = Device::new()?;
        let item = source.item;
        let size = item.Size()?;
        let input = dimensions(size)?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&gpu.winrt, FORMAT, 2, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetMinUpdateInterval(TimeSpan {
            Duration: 10_000_000 / settings.fps as i64,
        });
        let _ = session.SetIncludeSecondaryWindows(false);
        if !settings.cursor {
            session.SetIsCursorCaptureEnabled(false).context(
                "This Windows version cannot hide the cursor. Enable Include cursor and retry",
            )?;
        }
        let closed = Arc::new(AtomicBool::new(false));
        let flag = closed.clone();
        let token = item.Closed(&TypedEventHandler::new(move |_, _| {
            flag.store(true, Ordering::Release);
            Ok(())
        }))?;
        let stream = Self {
            gpu,
            item,
            pool,
            session,
            token,
            closed,
            quality: settings.quality,
            input,
            canvas: settings.quality.canvas(input),
        };
        stream.session.StartCapture()?;
        Ok(stream)
    }

    pub fn poll(&mut self) -> Result<Option<Vec<u8>>> {
        ensure!(
            !self.closed.load(Ordering::Acquire),
            "The selected window or display is no longer available."
        );
        let mut latest = None;
        for _ in 0..2 {
            match self.pool.TryGetNextFrame() {
                Ok(frame) => {
                    if let Some(old) = latest.replace(frame) {
                        old.Close()?;
                    }
                }
                // A successful WinRT call returning null means the pool is empty.
                Err(e) if e.code().is_ok() => break,
                Err(e) => return Err(e.into()),
            }
        }
        let Some(frame) = latest else {
            return Ok(None);
        };
        let size = frame.ContentSize()?;
        let input = dimensions(size)?;
        if input != self.input {
            frame.Close()?;
            self.pool.Recreate(&self.gpu.winrt, FORMAT, 2, size)?;
            self.input = input;
            self.canvas = self.quality.canvas(input);
            self.gpu.staging = None;
            return Ok(None);
        }
        let bgr = {
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
            let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
            self.gpu.read(&texture, input, self.canvas)
        };
        frame.Close()?;
        bgr.map(Some)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.item.RemoveClosed(self.token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
