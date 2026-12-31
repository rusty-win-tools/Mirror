using System.Runtime.InteropServices;
using System.Text.Json.Serialization;
using Windows.Foundation;
using Windows.Graphics;
using Windows.Graphics.Capture;
using Windows.Graphics.DirectX;
using Windows.Graphics.DirectX.Direct3D11;
using Windows.Graphics.Imaging;
using Windows.Storage.Streams;

namespace RustyPreview;

internal sealed record MirrorPicture(
    [property: JsonPropertyName("quality")] string Quality,
    [property: JsonPropertyName("fps")] int Fps,
    [property: JsonPropertyName("cursor")] bool Cursor)
{
    internal static (int Width, int Height, float Compression) Canvas(string quality, SizeInt32 input)
    {
        var (w, h, compression) = quality switch
        {
            "Economy" => (960, 540, .60f),
            "Balanced" => (1280, 720, .76f),
            "Sharp" => (1920, 1080, .88f),
            _ => throw new InvalidOperationException("Choose a picture preset.")
        };
        if (input.Height > input.Width) (w, h) = (h, w);
        if (input.Width <= w && input.Height <= h) return (input.Width, input.Height, compression);
        if (input.Width * h > input.Height * w) h = Math.Max(1, input.Height * w / input.Width);
        else w = Math.Max(1, input.Width * h / input.Height);
        return (w, h, compression);
    }
}

internal sealed record MirrorFrame(int Width, int Height, byte[] Jpeg);

internal sealed class MirrorCapture : IDisposable
{
    private const DirectXPixelFormat Format = DirectXPixelFormat.B8G8R8A8UIntNormalized;
    private readonly MirrorPicture picture;
    private readonly IDirect3DDevice device;
    private Direct3D11CaptureFramePool? pool;
    private GraphicsCaptureSession? session;
    private SizeInt32 input;

    internal static bool Allowed(SizeInt32 size) => size.Width is >= 1 and <= 8192 &&
        size.Height is >= 1 and <= 8192 && size.Width * size.Height <= 14_000_000;

    internal static SizeInt32 Validate(SizeInt32 size)
    {
        if (!Allowed(size))
            throw new InvalidOperationException("Restore the window or choose a smaller source (14 MP, 8192 pixels per side).");
        return size;
    }

    internal MirrorCapture(GraphicsCaptureItem source, MirrorPicture picture)
    {
        this.picture = picture;
        input = Validate(source.Size);
        device = CreateDevice();
        try
        {
            pool = Direct3D11CaptureFramePool.CreateFreeThreaded(device, Format, 2, input);
            session = pool.CreateCaptureSession(source);
            if (!picture.Cursor)
            {
                if (!OperatingSystem.IsWindowsVersionAtLeast(10, 0, 19041))
                    throw new InvalidOperationException("This Windows version cannot hide the cursor. Enable Include cursor and retry.");
                session.IsCursorCaptureEnabled = false;
            }
            session.StartCapture();
        }
        catch
        {
            Dispose();
            throw;
        }
    }

    internal async Task<MirrorFrame?> ReadAsync()
    {
        if (pool == null) return null;
        SizeInt32 size;
        SoftwareBitmap? pixels = null;
        using (var frame = pool.TryGetNextFrame())
        {
            if (frame == null) return null;
            size = Validate(frame.ContentSize);
            if (size.Width == input.Width && size.Height == input.Height)
            {
                // Never encode undefined pixels outside the current content rectangle.
                var surface = frame.Surface;
                if (surface.Description.Width != size.Width || surface.Description.Height != size.Height) return null;
                pixels = await SoftwareBitmap.CreateCopyFromSurfaceAsync(surface, BitmapAlphaMode.Straight);
            }
        }
        if (pixels == null)
        {
            pool.Recreate(device, Format, 2, size);
            input = size;
            return null;
        }
        using var source = pixels;
        if (session == null) return null;
        using var masked = SoftwareBitmap.Convert(source, BitmapPixelFormat.Bgra8, BitmapAlphaMode.Premultiplied);
        var (width, height, quality) = MirrorPicture.Canvas(picture.Quality, size);
        using var stream = new InMemoryRandomAccessStream();
        var encoder = await BitmapEncoder.CreateAsync(BitmapEncoder.JpegEncoderId, stream,
            new BitmapPropertySet { ["ImageQuality"] = new BitmapTypedValue(quality, PropertyType.Single) });
        encoder.SetSoftwareBitmap(masked);
        encoder.BitmapTransform.ScaledWidth = (uint)width;
        encoder.BitmapTransform.ScaledHeight = (uint)height;
        encoder.BitmapTransform.InterpolationMode = BitmapInterpolationMode.Linear;
        await encoder.FlushAsync();
        if (session == null) return null;
        if (stream.Size is < 4 or > 4 * 1024 * 1024)
            throw new InvalidDataException("Unexpected JPEG size. Try a lower picture preset.");
        using var reader = new DataReader(stream.GetInputStreamAt(0));
        if (await reader.LoadAsync((uint)stream.Size) != stream.Size) throw new IOException("Incomplete JPEG frame.");
        var data = new byte[(int)stream.Size];
        reader.ReadBytes(data);
        return new(width, height, data);
    }

    public void Dispose()
    {
        session?.Dispose();
        session = null;
        pool?.Dispose();
        pool = null;
        device.Dispose();
    }

    [DllImport("d3d11.dll", ExactSpelling = true)]
    private static extern int D3D11CreateDevice(nint adapter, uint driver, nint software, uint flags, nint levels,
        uint count, uint sdkVersion, out nint device, nint level, nint context);

    [DllImport("d3d11.dll", ExactSpelling = true)]
    private static extern int CreateDirect3D11DeviceFromDXGIDevice(nint dxgi, out nint device);

    private static IDirect3DDevice CreateDevice()
    {
        const uint hardware = 1, warp = 5, bgraSupport = 0x20, sdkVersion = 7;
        nint native = 0, dxgi = 0, wrapped = 0;
        try
        {
            if (D3D11CreateDevice(0, hardware, 0, bgraSupport, 0, 0, sdkVersion, out native, 0, 0) < 0)
                Marshal.ThrowExceptionForHR(D3D11CreateDevice(0, warp, 0, bgraSupport, 0, 0, sdkVersion, out native, 0, 0));
            var dxgiId = new Guid("54EC77FA-1377-44E6-8C32-88FD5F44C84C");
            Marshal.ThrowExceptionForHR(Marshal.QueryInterface(native, in dxgiId, out dxgi));
            Marshal.ThrowExceptionForHR(CreateDirect3D11DeviceFromDXGIDevice(dxgi, out wrapped));
            return WinRT.MarshalInterface<IDirect3DDevice>.FromAbi(wrapped);
        }
        finally
        {
            if (wrapped != 0) Marshal.Release(wrapped);
            if (dxgi != 0) Marshal.Release(dxgi);
            if (native != 0) Marshal.Release(native);
        }
    }
}
