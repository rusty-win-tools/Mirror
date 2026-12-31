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
    private readonly Grid canvas = new() { Background = new SolidColorBrush(Colors.Black) };
    private readonly Image image = new();
    private readonly TextBlock liveTitle = Heading("");
    private readonly TextBlock stats = Body("");
    private readonly TextBlock videoHint = new()
    {
        Foreground = new SolidColorBrush(Colors.White), TextWrapping = TextWrapping.Wrap,
        HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(20)
    };
    private readonly ComboBox scale = new() { ItemsSource = new[] { "Fit", "Fill", "1:1" }, SelectedIndex = 0, MinWidth = 96 };
    private readonly ToggleSwitch preview = new() { OnContent = "Preview on", OffContent = "Preview off" };
    private readonly StackPanel fullscreenActions = Bar();
    private readonly Button fullButton = new() { Content = "Full screen" };
    private bool fullscreen;

    private void BuildVideo()
    {
        AutomationProperties.SetName(image, "Current Mirror picture");
        AutomationProperties.SetName(scale, "Picture size");
        AutomationProperties.SetName(preview, "Show a local preview without pausing sharing");
        AutomationProperties.SetName(videoHint, "Picture status");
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
        canvas.Children.Add(videoHint);
        video.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        video.RowDefinitions.Add(new RowDefinition());
        video.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        fullscreenActions.Visibility = Visibility.Collapsed;
        fullButton.Click += (_, _) => SetFullscreen(!fullscreen);
        fullscreenActions.Children.Add(ActionButton("Stop", StopAsync, true));
        var commands = Bar(scale, preview, fullButton, fullscreenActions);
        var details = Column(liveTitle, commands);
        Grid.SetRow(canvas, 1);
        Grid.SetRow(stats, 2);
        video.Children.Add(details);
        video.Children.Add(canvas);
        video.Children.Add(stats);
    }

    private void SetHint()
    {
        videoHint.Visibility = ShowIf(image.Source == null);
        videoHint.Text = sending && !preview.IsOn ? "Preview off  ·  Still sharing the selected source." : "Waiting for a new picture…";
    }

    private void StartVideo(string address)
    {
        video.Visibility = Visibility.Visible;
        liveTitle.Text = sending ? $"Sharing {source?.DisplayName} with {address}" : $"Viewing an encrypted picture from {address}";
        liveTitle.TextTrimming = TextTrimming.CharacterEllipsis;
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
        string size = state.Frames == 0 ? "Waiting for first frame" : $"{state.Size[0]} × {state.Size[1]}";
        string age = state.Age is >= 2 ? $"\nLast picture {state.Age:0.0} s ago. A still or minimized source may not update." : "";
        stats.Text = $"{size}   ·   {state.Fps:0.0} fps   ·   {PictureBytes(state.BytesPerSecond)}/s   ·   " +
            $"{state.Frames:N0} frames   ·   {PictureBytes(state.Bytes)} of pictures   ·   {Elapsed(state)}{age}" +
            $"\n{shortcutHint.Text} " + (sending ? "Minimizing Mirror ends sharing." : "F11 for full screen. Esc returns to the window.");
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
            video.Background = (Brush)Application.Current.Resources["ApplicationPageBackgroundThemeBrush"];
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
