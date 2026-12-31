using System.Runtime.InteropServices;

namespace RustyPreview;

internal sealed class StopShortcut : IDisposable
{
    private const int Id = 0x4D72;
    private const uint HotkeyMessage = 0x0312;
    private readonly nint window;
    private readonly Procedure callback;

    private StopShortcut(nint window, Action stop)
    {
        this.window = window;
        callback = (hwnd, message, key, data, _, _) =>
        {
            if (message == HotkeyMessage && key == Id)
            {
                stop();
                return 0;
            }
            return DefSubclassProc(hwnd, message, key, data);
        };
    }

    internal static StopShortcut? TryInstall(nint window, Action stop)
    {
        const uint controlAltNoRepeat = 0x4003;
        var shortcut = new StopShortcut(window, stop);
        if (!SetWindowSubclass(window, shortcut.callback, Id, 0)) return null;
        if (RegisterHotKey(window, Id, controlAltNoRepeat, 'X')) return shortcut;
        RemoveWindowSubclass(window, shortcut.callback, Id);
        return null;
    }

    public void Dispose()
    {
        UnregisterHotKey(window, Id);
        RemoveWindowSubclass(window, callback, Id);
    }

    private delegate nint Procedure(nint hwnd, uint message, nuint key, nint data, nuint id, nuint reference);
    [DllImport("comctl32.dll", ExactSpelling = true)]
    private static extern bool SetWindowSubclass(nint hwnd, Procedure procedure, nuint id, nuint reference);
    [DllImport("comctl32.dll", ExactSpelling = true)]
    private static extern bool RemoveWindowSubclass(nint hwnd, Procedure procedure, nuint id);
    [DllImport("comctl32.dll", ExactSpelling = true)]
    private static extern nint DefSubclassProc(nint hwnd, uint message, nuint key, nint data);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern bool RegisterHotKey(nint hwnd, int id, uint modifiers, uint key);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern bool UnregisterHotKey(nint hwnd, int id);
}
