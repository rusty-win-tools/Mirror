using Microsoft.UI;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Foundation;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly Grid video = new() { Visibility = Visibility.Collapsed, RowSpacing = 10 };
    private readonly Grid canvas = new();
    private readonly SolidColorBrush letterbox = new(Colors.Black);
    private readonly Image image = new();
    private readonly TextBlock liveTitle = Heading("");
    private readonly TextBlock liveSize = RustyUi.Cell("", true);
    private readonly TextBlock liveFps = RustyUi.Cell("", true);
    private readonly TextBlock liveRate = RustyUi.Cell("", true);
    private readonly TextBlock liveFrames = RustyUi.Cell("", true);
    private readonly TextBlock liveBytes = RustyUi.Cell("", true);
    private readonly TextBlock liveElapsed = RustyUi.Cell("", true);
    private readonly TextBlock videoKeys = Hint("");
    private readonly TextBlock ageWarning = Body("");
    private readonly Border previewOff = RustyUi.Empty("\uE72D", "Local preview off",
        "You’re still sharing the selected source. Turn on Preview to see the picture here.");
    private readonly Border waitingPicture = RustyUi.Empty("\uE714", "Waiting for a new picture",
        "A still or minimized source may not send an update.");
    private readonly ComboBox scale = new() { ItemsSource = new[] { "Fit", "Fill", "1:1" }, SelectedIndex = 0, MinWidth = 96 };
    private readonly ToggleSwitch preview = new() { OnContent = "Preview on", OffContent = "Preview off" };
    private readonly Panel fullscreenActions = RustyUi.Toolbar();
    private readonly Button fullButton = new() { Content = "Full screen" };
    private bool fullscreen;

    private void BuildVideo()
    {
        AutomationProperties.SetName(image, "Current Mirror picture");
        AutomationProperties.SetName(scale, "Picture size");
        AutomationProperties.SetName(preview, "Show a local preview without pausing sharing");
        ToolTipService.SetToolTip(fullButton, "Toggle full screen (F11). Esc returns to the window.");
        scale.SelectionChanged += (_, _) =>
        {
            viewerMode.SelectedIndex = scale.SelectedIndex;
            FitVideo();
        };
        preview.Toggled += (_, _) =>
        {
            if (!sending) return;
            if (!preview.IsOn) image.Source = null;
            SetHint();
        };
        canvas.SizeChanged += (_, args) =>
        {
            canvas.Clip = new RectangleGeometry { Rect = new Rect(0, 0, args.NewSize.Width, args.NewSize.Height) };
            FitVideo();
        };
        image.DoubleTapped += (_, args) => { args.Handled = true; if (!sending) SetFullscreen(!fullscreen); };
        canvas.Children.Add(image);
        foreach (var message in new[] { waitingPicture, previewOff })
        {
            message.HorizontalAlignment = HorizontalAlignment.Center;
            message.VerticalAlignment = VerticalAlignment.Center;
            message.MaxWidth = 420;
            canvas.Children.Add(message);
        }
        video.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        video.RowDefinitions.Add(new RowDefinition());
        video.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        fullscreenActions.Visibility = Visibility.Collapsed;
        fullButton.Click += (_, _) => SetFullscreen(!fullscreen);
        fullscreenActions.Children.Add(ActionButton("Stop", StopAsync, true));
        var commands = RustyUi.Toolbar(scale, preview, fullButton, fullscreenActions);
        commands.HorizontalAlignment = HorizontalAlignment.Right;
        var details = RustyUi.Pair(liveTitle, commands, 700, 1.14);
        var picture = RustyUi.Cells((Reading("Resolution", liveSize), 1.18), (Reading("Frame rate", liveFps), 1),
            (Reading("Image rate", liveRate), 1.2));
        var stats = Column(ageWarning, RustyUi.Inset(RustyUi.Pair(picture,
            Totals(liveFrames, liveBytes, liveElapsed), 670, 1.12)), videoKeys);
        stats.Spacing = 6;
        Grid.SetRow(canvas, 1);
        Grid.SetRow(stats, 2);
        video.Children.Add(details);
        video.Children.Add(canvas);
        video.Children.Add(stats);
        video.ActualThemeChanged += (_, _) =>
        {
            if (fullscreen) video.Background = Root.Background;
        };
    }

    private static Grid Totals(TextBlock frames, TextBlock bytes, TextBlock elapsed) =>
        RustyUi.Cells((Reading("Frames", frames), 1), (Reading("Picture data", bytes), 1.25), (Reading("Elapsed", elapsed), .88));

    private void SetHint()
    {
        bool off = sending && !preview.IsOn;
        previewOff.Visibility = ShowIf(off);
        waitingPicture.Visibility = ShowIf(!off && image.Source == null);
        canvas.Background = image.Source == null ? null : letterbox;
    }

    private void StartVideo(string address)
    {
        video.Visibility = Visibility.Visible;
        liveTitle.Text = sending ? $"Sharing {source?.DisplayName} with {address}" : $"Viewing an encrypted picture from {address}";
        ToolTipService.SetToolTip(liveTitle, liveTitle.Text);
        videoKeys.Text = $"{shortcutHint.Text} " + (sending ? "Minimizing Mirror ends sharing."
            : "F11 toggles full screen. Esc returns to the window.");
        preview.Visibility = ShowIf(sending);
        scale.Visibility = fullButton.Visibility = ShowIf(!sending);
        preview.IsOn = false;
        image.Source = null;
        SetHint();
    }

    private static string Elapsed(LinkState state)
    {
        long seconds = state.Elapsed ?? 0;
        return $"{seconds / 60:00}:{seconds % 60:00}";
    }

    private static string PictureBytes(ulong bytes) => bytes switch
    {
        < 1024 => $"{bytes} B",
        < 1048576 => $"{bytes / 1024d:0.##} KiB",
        _ => $"{bytes / 1048576d:0.##} MiB"
    };

    private void UpdateStats(LinkState state)
    {
        static void Set(TextBlock cell, string value)
        {
            if (cell.Text != value) cell.Text = value;
        }
        Set(liveSize, state.Frames == 0 ? "—" : $"{state.Size[0]} × {state.Size[1]}");
        Set(liveFps, $"{state.Fps:0.0} fps");
        Set(liveRate, $"{PictureBytes(state.BytesPerSecond)}/s");
        Set(liveFrames, $"{state.Frames:N0}");
        Set(liveBytes, PictureBytes(state.Bytes));
        Set(liveElapsed, Elapsed(state));
        ageWarning.Visibility = ShowIf(state.Age is >= 2);
        if (state.Age is >= 2)
            Set(ageWarning, $"Last picture {state.Age:0.0} s ago. A still or minimized source may not update.");
    }

    private async Task DisplayAsync(byte[] jpeg, long token)
    {
        using var memory = new MemoryStream(jpeg, false);
        using var stream = memory.AsRandomAccessStream();
        var bitmap = new BitmapImage();
        await bitmap.SetSourceAsync(stream);
        if (!IsCurrent(token) || (sending && !preview.IsOn)) return;
        image.Source = bitmap;
        FitVideo();
        SetHint();
    }

    private void FitVideo()
    {
        if (!sending && scale.SelectedIndex == 2 && image.Source is BitmapImage bitmap)
        {
            image.HorizontalAlignment = HorizontalAlignment.Center;
            image.VerticalAlignment = VerticalAlignment.Center;
            image.Width = bitmap.PixelWidth / Root.XamlRoot.RasterizationScale;
            image.Height = bitmap.PixelHeight / Root.XamlRoot.RasterizationScale;
            image.Stretch = Stretch.Fill;
        }
        else
        {
            image.HorizontalAlignment = HorizontalAlignment.Stretch;
            image.VerticalAlignment = VerticalAlignment.Stretch;
            image.Width = image.Height = double.NaN;
            image.Stretch = !sending && scale.SelectedIndex == 1 ? Stretch.UniformToFill : Stretch.Uniform;
        }
    }

    private void SetFullscreen(bool value)
    {
        if (value == fullscreen || (value && (sending || sessionPage.Visibility != Visibility.Visible || connection?.Stage != "Live"))) return;
        if (value)
        {
            AppWindow.SetPresenter(AppWindowPresenterKind.FullScreen);
            sessionPage.Children.Remove(video);
            Grid.SetRowSpan(video, 2);
            video.Padding = new Thickness(20);
            video.Background = Root.Background;
            Root.Children.Add(video);
        }
        else
        {
            AppWindow.SetPresenter(AppWindowPresenterKind.Default);
            Root.Children.Remove(video);
            Grid.SetRowSpan(video, 1);
            video.Padding = new Thickness(0);
            video.Background = null;
            sessionPage.Children.Add(video);
        }
        fullButton.Content = value ? "Exit full screen" : "Full screen";
        fullscreenActions.Visibility = ShowIf(value);
        fullscreen = value;
    }
}
