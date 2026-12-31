using System.Text.Json;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.Graphics.Capture;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record ConnectionReview(ulong Review, string Address, MirrorPicture? Settings);
    private readonly List<(StackPanel Panel, Button Status, TextBlock Shortcut)> sessionActions = [];
    private readonly ContentControl shareForm = Form();
    private readonly ContentControl receiveForm = Form();
    private readonly TextBlock sourceName = Body("No source selected");
    private readonly TextBlock pictureNote = Body("Pick a source to see its transmission size.");
    private readonly TextBox endpoint = new()
    {
        Header = "Receiver’s invitation", PlaceholderText = "IPv4 address:port", MaxLength = 32,
        IsSpellCheckEnabled = false, IsTextPredictionEnabled = false
    };
    private readonly ComboBox quality = new()
    {
        Header = "Picture preset", ItemsSource = new[] { "Economy · 540p", "Balanced · 720p", "Sharp · 1080p" },
        SelectedIndex = 1, HorizontalAlignment = HorizontalAlignment.Stretch
    };
    private readonly NumberBox fps = new()
    {
        Header = "Frame rate limit", Value = 15, Minimum = 5, Maximum = 30,
        SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Inline
    };
    private readonly CheckBox cursor = new() { Content = "Include cursor", IsChecked = true };
    private readonly ComboBox addresses = new() { Header = "Private IPv4 address", HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly ComboBox viewerMode = new() { Header = "Picture size", ItemsSource = new[] { "Fit", "Fill", "1:1" }, SelectedIndex = 0 };
    private readonly TextBlock adapterNote = Body("Select a private address on the network shared with the sender.");
    private GraphicsCaptureItem? source;
    private MirrorPicture savedPicture = new("Balanced", 15, true);
    private bool choosing, loading, defaultsLoaded, defaultsFailed, saving, refreshing, reviewing;
    private string Preset => quality.SelectedIndex switch { 0 => "Economy", 2 => "Sharp", _ => "Balanced" };
    private bool PictureEdited => savedPicture.Quality != Preset || savedPicture.Fps != fps.Value ||
        savedPicture.Cursor != (cursor.IsChecked == true);

    private static ContentControl Form() => new() { HorizontalContentAlignment = HorizontalAlignment.Stretch };
    private static TextBlock Body(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static StackPanel Column(params UIElement[] items)
    {
        var panel = new StackPanel { Spacing = 10 };
        foreach (var item in items) panel.Children.Add(item);
        return panel;
    }

    private static StackPanel Bar(params UIElement[] items)
    {
        var panel = Column(items);
        panel.Orientation = Orientation.Horizontal;
        return panel;
    }

    private static ScrollViewer Page(params UIElement[] items)
    {
        var content = Column(items);
        content.Padding = new Thickness(0, 0, 12, 18);
        return new ScrollViewer { Content = content };
    }

    private Button Jump(string title, int page) => ActionButton(title, () =>
    {
        GoTo(page);
        return Task.CompletedTask;
    });

    private StackPanel SessionActions()
    {
        var status = Jump("Session", 2);
        var hint = Caption("");
        hint.VerticalAlignment = VerticalAlignment.Center;
        var actions = Bar(hint, status, ActionButton("Stop", StopAsync, true));
        actions.Visibility = Visibility.Collapsed;
        sessionActions.Add((actions, status, hint));
        return actions;
    }

    private void BuildPages()
    {
        CanClosePreviewAsync = async () =>
        {
            if (choosing || saving || stopping || reviewing) return false;
            if (running) await StopAsync();
            return !running && (!PictureEdited || await ConfirmAsync("Discard picture changes?",
                "Preset, frame rate and cursor changes are not saved. Choose Cancel and Save defaults on Share to keep them.", "Discard and close"));
        };
        sessionTimer.Tick += async (_, _) => await GuardAsync(PollAsync);
        AppWindow.Changed += async (_, _) =>
        {
            if (running && sending && !SenderVisible()) await GuardAsync(StopAsync);
        };
        AddAccelerator(VirtualKey.X, VirtualKeyModifiers.Control | VirtualKeyModifiers.Menu,
            async () => await GuardAsync(StopAsync));
        AddAccelerator(VirtualKey.F11, VirtualKeyModifiers.None, () => SetFullscreen(!fullscreen));
        AddAccelerator(VirtualKey.Escape, VirtualKeyModifiers.None, () => SetFullscreen(false));
        quality.SelectionChanged += (_, _) => ShowPictureSize();
        viewerMode.SelectionChanged += (_, _) => scale.SelectedIndex = viewerMode.SelectedIndex;
        sourceName.IsTextSelectionEnabled = true;
        AddPage("Share", "\uE72D", BuildShare(), LoadDefaultsAsync, SessionActions());
        AddPage("Receive", "\uE896", BuildReceive(), RefreshAddressesAsync, SessionActions());
        AddPage("Session", "\uE714", BuildSession(), commands: SessionActions());
        AddPage("Wireless display", "\uE826", BuildWireless(), commands: SessionActions());
    }

    private bool SenderVisible() => AppWindow.IsVisible &&
        AppWindow.Presenter is not OverlappedPresenter { State: OverlappedPresenterState.Minimized };

    private void UpdateForms()
    {
        shareForm.IsEnabled = !running && !choosing && !saving && !loading && !reviewing;
        receiveForm.IsEnabled = !running && !refreshing && !reviewing;
    }

    private ScrollViewer BuildShare()
    {
        shareForm.Content = Column(
            Card(Column(Heading("1   Choose what to share"), sourceName,
                Bar(ActionButton("Choose window or display…", PickAsync, true), ActionButton("Clear", () =>
                {
                    Select(null);
                    return Task.CompletedTask;
                })),
                Body("Choose a window when possible. A display can include private notifications and other apps. Selecting a source does not start capture."))),
            Card(Column(Heading("2   Set the picture"), quality, pictureNote, fps,
                Bar(cursor, ActionButton("Save defaults", SaveDefaultsAsync), ActionButton("Reload defaults", async () =>
                {
                    if (PictureEdited && !await ConfirmAsync("Reload saved choices?",
                        "Discard the current picture changes. The source and invitation stay selected.", "Reload")) return;
                    defaultsLoaded = false;
                    await LoadDefaultsAsync();
                })),
                Body("5–30 fps. Smaller sources aren’t enlarged. Only these picture choices are saved, never the source, invitation or frames."))),
            Card(Column(Heading("3   Connect to a receiver"), endpoint,
                Body("Use Receive on the other PC. Check all six code groups on both screens before approving. No audio, keyboard, remote control or file transfer. Minimizing the sender stops sharing."),
                ActionButton("Connect to compare codes", ConnectAsync, true))));
        return Page(shareForm);
    }

    private ScrollViewer BuildReceive()
    {
        receiveForm.Content = Column(
            Card(Column(Heading("Invite one sender"), Body("Only on a trusted local network. Refresh reads your adapter addresses; it doesn’t look for other devices."),
                addresses, adapterNote, Bar(ActionButton("Refresh", RefreshAddressesAsync),
                    ActionButton("Create invitation", InviteAsync, true)))),
            Card(Column(Heading("Viewer"), viewerMode,
                Body("Fit shows the entire picture. Fill crops the edges. 1:1 centers actual pixels. Double-click or press F11 for full screen and Esc to return."))),
            Card(Column(Heading("Verify the person, not just the address"),
                Body("Give the sender the full invitation privately. It expires after two minutes or one connection. Windows may ask for firewall permission; allow only trusted networks if permitted."),
                Body("Compare every group in person or on a separate trusted call. Decline unexpected connections or different codes. Viewing begins only after you both approve."))));
        return Page(receiveForm);
    }

    private ScrollViewer BuildWireless()
    {
        Button Open(string label, string uri, bool primary = false) => ActionButton(label, async () =>
        {
            if (!await Launcher.LaunchUriAsync(new Uri(uri))) Notify("Windows couldn’t open that control. Try the shortcut or Settings.");
        }, primary);
        return Page(
            Card(Column(Heading("Cast using Windows"),
                Body("Open Cast or press Win+K. Choose a compatible Miracast display and approve there. Use Win+P for Duplicate or Extend."),
                Bar(Open("Open Cast", "ms-settings-connectabledevices:devicediscovery", true), Open("Display settings", "ms-settings:display")))),
            Card(Column(Heading("Project to this PC"),
                Body("Check Projecting to this PC and the optional Wireless Display app. Require approval every time. Support depends on Wi-Fi, drivers and hardware."),
                Open("Projection settings", "ms-settings:project"))),
            Card(Column(Heading("Separate from Mirror"),
                Body("Windows manages these connections. Mirror’s pairing code, encryption and Stop button don’t apply. Use Win+K again to disconnect."))));
    }

    private async Task LoadDefaultsAsync()
    {
        if (defaultsLoaded || loading || running || reviewing) return;
        loading = true;
        UpdateForms();
        try
        {
            var defaults = (await CallAsync(new { op = "defaults" })).Deserialize<MirrorPicture>()
                ?? throw new InvalidDataException("Picture defaults unavailable.");
            quality.SelectedIndex = defaults.Quality switch { "Economy" => 0, "Sharp" => 2, _ => 1 };
            fps.Value = defaults.Fps;
            cursor.IsChecked = defaults.Cursor;
            savedPicture = defaults;
            defaultsFailed = false;
        }
        catch
        {
            defaultsFailed = true;
            throw;
        }
        finally
        {
            defaultsLoaded = true;
            loading = false;
            UpdateForms();
        }
    }

    private MirrorPicture GetPicture()
    {
        if (!double.IsInteger(fps.Value) || fps.Value is < 5 or > 30)
            throw new InvalidOperationException("Choose a whole number from 5 to 30 fps.");
        return new(Preset, (int)fps.Value, cursor.IsChecked == true);
    }

    private async Task SaveDefaultsAsync()
    {
        if (defaultsFailed && !await ConfirmAsync("Replace unreadable picture defaults?",
            "This replaces this preview’s existing picture preferences. Cancel to repair them instead.", "Replace defaults")) return;
        saving = true;
        UpdateForms();
        try
        {
            var settings = GetPicture();
            await CallAsync(new { op = "save", settings, original = savedPicture, replaceUnreadable = defaultsFailed });
            savedPicture = settings;
            defaultsFailed = false;
            Notify("Saved only your picture preset, frame limit and cursor choice.", InfoBarSeverity.Success);
        }
        finally { saving = false; UpdateForms(); }
    }

    private async Task RefreshAddressesAsync()
    {
        if (running || refreshing || reviewing) return;
        refreshing = true;
        UpdateForms();
        var previous = addresses.SelectedItem as string;
        addresses.ItemsSource = null;
        adapterNote.Text = "Reading local adapter addresses…";
        try
        {
            string[] available = (await CallAsync(new { op = "addresses" })).Deserialize<string[]>() ?? [];
            addresses.ItemsSource = available;
            addresses.SelectedIndex = available.Length == 0 ? -1 : Math.Max(0, Array.IndexOf(available, previous));
            adapterNote.Text = available.Length == 0 ? "No private address available. Join a trusted local network, then refresh."
                : "Select the network shared with the other PC. No invitation is open yet.";
        }
        catch
        {
            adapterNote.Text = "Couldn’t read adapter addresses. Try Refresh.";
            throw;
        }
        finally { refreshing = false; UpdateForms(); }
    }

    private async Task PickAsync()
    {
        if (!GraphicsCaptureSession.IsSupported())
            throw new InvalidOperationException("Windows Graphics Capture isn’t available on this PC.");
        choosing = true;
        UpdateForms();
        try
        {
            var picker = new GraphicsCapturePicker();
            WinRT.Interop.InitializeWithWindow.Initialize(picker, Hwnd);
            var selection = await picker.PickSingleItemAsync();
            if (selection == null) return;
            MirrorCapture.Validate(selection.Size);
            Select(selection);
        }
        finally { choosing = false; UpdateForms(); }
    }

    private void Select(GraphicsCaptureItem? selection)
    {
        if (source != null) source.Closed -= SourceClosed;
        source = selection;
        if (source != null) source.Closed += SourceClosed;
        sourceName.Text = source == null ? "No source selected" : $"{source.DisplayName}   ·   {source.Size.Width} × {source.Size.Height}";
        ShowPictureSize();
    }

    private void ShowPictureSize()
    {
        if (source == null)
        {
            pictureNote.Text = "Choose a source to see its transmission size. Portrait sources use rotated bounds.";
            return;
        }
        var size = source.Size;
        if (!MirrorCapture.Allowed(size))
        {
            pictureNote.Text = "Restore or resize this source before sharing.";
            return;
        }
        var output = MirrorPicture.Canvas(Preset, size);
        pictureNote.Text = $"Current output: {output.Width} × {output.Height} pixels. Resizing the source adjusts this automatically.";
    }

    private void SourceClosed(GraphicsCaptureItem item, object args) => DispatcherQueue.TryEnqueue(async () =>
    {
        if (source != item) return;
        Select(null);
        if (running && sending) await GuardAsync(StopAsync);
        Notify("The selected source closed. Choose a new window or display.");
    });

    private async Task ConnectAsync()
    {
        var selected = source ?? throw new InvalidOperationException("Choose a window or display first.");
        string address = endpoint.Text.Trim();
        if (address.Length == 0) throw new InvalidOperationException("Enter the receiver’s full invitation.");
        var settings = GetPicture();
        if (!settings.Cursor && !OperatingSystem.IsWindowsVersionAtLeast(10, 0, 19041))
            throw new InvalidOperationException("This Windows version cannot hide the cursor. Choose Include cursor before connecting.");
        var size = MirrorPicture.Canvas(settings.Quality, MirrorCapture.Validate(selected.Size));
        await ReviewConnectionAsync(new { op = "review_share", endpoint = address, hwnd = (long)Hwnd, settings },
            selected, settings, $"{selected.DisplayName}\n{settings.Quality} · {size.Width} × {size.Height} · {settings.Fps} fps · cursor {(settings.Cursor ? "included" : "hidden")}");
    }

    private async Task InviteAsync()
    {
        if (addresses.SelectedItem is not string ip) throw new InvalidOperationException("Select a private adapter address first.");
        await ReviewConnectionAsync(new { op = "review_invite", ip }, null, null, "");
    }

    private async Task ReviewConnectionAsync(object request, GraphicsCaptureItem? selected, MirrorPicture? settings, string summary)
    {
        if (reviewing || running || stopping) return;
        reviewing = true;
        UpdateForms();
        try
        {
            var review = (await CallAsync(request)).Deserialize<ConnectionReview>(JsonSerializerOptions.Web)
                ?? throw new InvalidDataException("Connection review unavailable.");
            if (review.Settings != settings) throw new InvalidDataException("The picture choices changed. Review again.");
            bool share = selected != null;
            bool confirmed = share
                ? await ConfirmAsync("Connect to compare codes?", $"{summary}\nReceiver: {review.Address}\n\n" +
                    "Connect once over a trusted local network. No capture until both people compare and approve the codes. A viewer could record the picture. This review expires after two minutes.", "Connect")
                : await ConfirmAsync("Create a two-minute invitation?",
                    $"Listen on {review.Address} using a temporary port. One sender can connect. Compare all six code groups before accepting any picture.", "Create invitation");
            if (!confirmed || (share && (selected != source || !SenderVisible())))
            {
                await CallAsync(new { op = "discard_review", review = review.Review });
                return;
            }
            await BeginAsync(new { op = share ? "share" : "invite", review = review.Review, confirmed = true }, settings);
        }
        finally { reviewing = false; UpdateForms(); }
    }
}
