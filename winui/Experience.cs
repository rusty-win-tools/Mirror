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
    private readonly List<(Panel Panel, Button Status, TextBlock Shortcut)> sessionActions = [];
    private readonly ContentControl shareForm = Form();
    private readonly ContentControl receiveForm = Form();
    private readonly TextBlock sourceName = Body("No source selected");
    private readonly Button clearSource = new() { Content = "Clear", Visibility = Visibility.Collapsed };
    private readonly StackPanel sourceStats = Column();
    private readonly TextBlock inputSize = RustyUi.Cell("", true);
    private readonly TextBlock outputSize = RustyUi.Cell("", true);
    private readonly TextBlock pictureNote = Hint("");
    private readonly TextBlock defaultsNote = Hint("");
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
    private readonly ComboBox viewerMode = new()
    {
        Header = "Picture size", ItemsSource = new[] { "Fit", "Fill", "1:1" }, SelectedIndex = 0,
        HorizontalAlignment = HorizontalAlignment.Stretch
    };
    private readonly TextBlock adapterNote = Body("Select a private address on the network shared with the sender.");
    private GraphicsCaptureItem? source;
    private MirrorPicture savedPicture = new("Balanced", 15, true);
    private bool choosing, loading, defaultsLoaded, defaultsFailed, saving, refreshing, reviewing;
    private string Preset => quality.SelectedIndex switch { 0 => "Economy", 2 => "Sharp", _ => "Balanced" };
    private bool PictureEdited => savedPicture.Quality != Preset || savedPicture.Fps != fps.Value ||
        savedPicture.Cursor != (cursor.IsChecked == true);

    private static ContentControl Form() => new() { HorizontalContentAlignment = HorizontalAlignment.Stretch };
    private static TextBlock Body(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static TextBlock Hint(string text)
    {
        var hint = Caption(text);
        hint.TextWrapping = TextWrapping.Wrap;
        hint.TextTrimming = TextTrimming.None;
        return hint;
    }

    private static StackPanel Column(params UIElement[] items)
    {
        var panel = new StackPanel { Spacing = 10 };
        foreach (var item in items) panel.Children.Add(item);
        return panel;
    }

    private static StackPanel Reading(string label, TextBlock value)
    {
        var title = RustyUi.Cell(label, true, true);
        AutomationProperties.SetLabeledBy(value, title);
        return new StackPanel { Spacing = 2, Children = { title, value } };
    }

    private static Grid ShortcutRow(string action, string keys) =>
        RustyUi.Cells((Body(action), 1.8), (RustyUi.Cell(keys, true), 1));

    private static ScrollViewer Page(params UIElement[] items)
    {
        var content = Column(items);
        content.Spacing = 12;
        content.Padding = new Thickness(0, 0, 8, 12);
        return new ScrollViewer { Content = content };
    }

    private Button Jump(string title, int page) => ActionButton(title, () =>
    {
        GoTo(page);
        return Task.CompletedTask;
    });

    private Panel SessionActions()
    {
        var status = Jump("Session", 2);
        var hint = Caption("");
        hint.VerticalAlignment = VerticalAlignment.Center;
        var actions = RustyUi.Toolbar(hint, status, ActionButton("Stop", StopAsync, true));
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
        quality.SelectionChanged += (_, _) => { ShowPictureSize(); UpdateDefaultsNote(); };
        fps.ValueChanged += (_, _) => UpdateDefaultsNote();
        cursor.Checked += (_, _) => UpdateDefaultsNote();
        cursor.Unchecked += (_, _) => UpdateDefaultsNote();
        viewerMode.SelectionChanged += (_, _) => scale.SelectedIndex = viewerMode.SelectedIndex;
        sourceName.IsTextSelectionEnabled = true;
        clearSource.Click += (_, _) => Select(null);
        AutomationProperties.SetName(clearSource, "Clear the selected window or display");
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
        UpdateDefaultsNote();
    }

    private void UpdateDefaultsNote() => defaultsNote.Text = loading ? "Loading picture defaults…"
        : defaultsFailed ? "Couldn’t read your saved picture defaults. Reload to try again."
        : PictureEdited ? "Unsaved changes. Save defaults to reuse these picture choices next time."
        : "Only picture settings are saved. The source, invitation and frames aren’t stored.";

    private static Border VerificationGuide(bool sender) => Card(Column(
        Heading("Before you approve"),
        Body("Compare all six code groups in person or on a separate trusted call. Decline if anything differs or the connection is unexpected."),
        RustyUi.Inset(Hint(sender
            ? "Capture starts only after both people approve. The viewer can record the picture. Minimizing Mirror on this PC ends sharing."
            : "The invitation accepts one connection and expires after two minutes. Give the full address and port only to the sender you expect."))));

    private ScrollViewer BuildShare()
    {
        sourceStats.Children.Add(RustyUi.Cells((Reading("Source pixels", inputSize), 1), (Reading("Sent pixels", outputSize), 1)));
        sourceStats.Children.Add(pictureNote);
        ShowPictureSize();
        var picker = Card(Column(Heading("1   Choose a source"),
            RustyUi.Toolbar(ActionButton("Choose window or display…", PickAsync, true), clearSource),
            RustyUi.Inset(Column(sourceName, sourceStats)),
            Hint("Selecting a source doesn’t start capture. Prefer a window: a display can include notifications and other apps.")));
        var reload = ActionButton("Reload defaults", async () =>
        {
            if (PictureEdited && !await ConfirmAsync("Reload saved choices?",
                "Discard the current picture changes. The source and invitation stay selected.", "Reload")) return;
            defaultsLoaded = false;
            await LoadDefaultsAsync();
        });
        var picture = Card(Column(Heading("2   Set the picture"), RustyUi.Pair(quality, fps, 387, 1.19),
            Hint("5–30 fps. Lower the preset or frame rate on slow connections. Smaller sources aren’t enlarged."),
            cursor, RustyUi.Toolbar(ActionButton("Save defaults", SaveDefaultsAsync), reload), defaultsNote));
        var receiver = Card(Column(Heading("3   Connect to a receiver"),
            Body("On the other PC, open Receive and create an invitation on the same trusted network."),
            endpoint, ActionButton("Connect to compare codes", ConnectAsync, true),
            Hint("One-way video only. No audio, remote control or file transfer.")));
        shareForm.Content = RustyUi.Pair(Column(picker, picture), Column(receiver, VerificationGuide(true)), 748, 1.2);
        return Page(shareForm);
    }

    private ScrollViewer BuildReceive()
    {
        var invite = ActionButton("Create invitation", InviteAsync, true);
        invite.IsEnabled = false;
        addresses.SelectionChanged += (_, _) => invite.IsEnabled = addresses.SelectedItem is string;
        var network = Card(Column(Heading("Invite one sender"), addresses, adapterNote,
            RustyUi.Toolbar(invite, ActionButton("Refresh", RefreshAddressesAsync)),
            Hint("Refresh reads local adapters, not nearby devices. If Windows asks for firewall permission, allow only trusted networks if permitted.")));
        var viewing = Card(Column(Heading("Viewer"), viewerMode,
            Body("Fit shows the entire picture. Fill crops its edges. 1:1 centers the actual pixels."),
            RustyUi.Inset(Column(ShortcutRow("Toggle full screen", "F11"), ShortcutRow("Exit full screen", "Esc"),
                ShortcutRow("Stop in Mirror", "Ctrl+Alt+X"))),
            Hint("Double-click the picture to toggle full screen. Viewing begins only after you both approve.")));
        viewing.VerticalAlignment = VerticalAlignment.Top;
        receiveForm.Content = RustyUi.Pair(Column(network, VerificationGuide(false)), viewing, 715, 1.22);
        return Page(receiveForm);
    }

    private ScrollViewer BuildWireless()
    {
        Button Open(string label, string uri, bool primary = false) => ActionButton(label, async () =>
        {
            if (!await Launcher.LaunchUriAsync(new Uri(uri))) Notify("Windows couldn’t open that control. Try the shortcut or Settings.");
        }, primary);
        var cast = Card(Column(Heading("Cast using Windows"),
            Body("Choose a compatible Miracast display and approve the connection on that display."),
            RustyUi.Toolbar(Open("Open Cast", "ms-settings-connectabledevices:devicediscovery", true),
                Open("Display settings", "ms-settings:display")),
            RustyUi.Inset(Column(ShortcutRow("Connect or disconnect", "Win+K"), ShortcutRow("Duplicate or extend", "Win+P")))));
        var project = Card(Column(Heading("Project to this PC"),
            Body("Check Projecting to this PC and the optional Wireless Display app. Require approval every time."),
            Open("Projection settings", "ms-settings:project"),
            Hint("Support depends on Wi-Fi, drivers and display hardware.")));
        return Page(RustyUi.Pair(cast, project, 700),
            RustyUi.Inset(Body("Windows manages these connections. Mirror’s pairing code, encryption and Stop button don’t apply. Use Win+K to disconnect.")));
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
            "This replaces Mirror’s existing picture preferences. Cancel to repair them instead.", "Replace defaults")) return;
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
                : "Choose the address on the trusted network shared with the other PC. No invitation is open yet.";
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
        sourceName.Text = source?.DisplayName ?? "No source selected";
        ShowPictureSize();
    }

    private void ShowPictureSize()
    {
        clearSource.Visibility = sourceStats.Visibility = ShowIf(source != null);
        if (source == null) return;
        var size = source.Size;
        inputSize.Text = $"{size.Width} × {size.Height}";
        if (!MirrorCapture.Allowed(size))
        {
            outputSize.Text = "—";
            pictureNote.Text = "Restore or resize this source before sharing.";
            return;
        }
        var output = MirrorPicture.Canvas(Preset, size);
        outputSize.Text = $"{output.Width} × {output.Height}";
        pictureNote.Text = "Transmission follows source resizing. Portrait sources use rotated bounds.";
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
