using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record LinkState(bool Active, ulong Session, bool Sending, string Stage, string Peer, string Code,
        bool Approved, long? Remaining, bool Ready, ulong Frames, ulong Bytes, int[] Size, double? Age, byte[]? Jpeg,
        long? Elapsed, double Fps, ulong BytesPerSecond);

    private readonly DispatcherTimer sessionTimer = new();
    private readonly Grid sessionPage = new();
    private readonly StackPanel pending = Column();
    private readonly StackPanel idle = Column();
    private readonly StackPanel challenge = Column();
    private readonly TextBlock phase = Heading("");
    private readonly TextBlock guidance = Body("");
    private readonly TextBlock peer = Body("");
    private readonly TextBlock localRole = Heading("");
    private readonly TextBlock localDetail = Body("");
    private readonly TextBlock expires = RustyUi.Cell("", true);
    private readonly TextBlock shortcutHint = Body("");
    private readonly TextBlock lastSession = Body("");
    private readonly StackPanel summary = Column();
    private readonly StackPanel lastTotals = Column();
    private readonly ProgressBar countdown = new() { Maximum = 120, Visibility = Visibility.Collapsed };
    private readonly TextBlock code = new()
    {
        FontFamily = new FontFamily("Consolas"), FontSize = 22, TextWrapping = TextWrapping.Wrap,
        IsTextSelectionEnabled = true, TextAlignment = TextAlignment.Center, FlowDirection = FlowDirection.LeftToRight
    };
    private readonly ContentControl approval = Form();
    private readonly ProgressRing busy = new() { Width = 22, Height = 22 };
    private StopShortcut? shortcut;
    private LinkState? connection;
    private MirrorPicture? options;
    private MirrorCapture? capture;
    private bool running, sending, stopping, polling, approving, accepted;
    private long generation;

    private Grid BuildSession()
    {
        idle.Children.Add(RustyUi.Empty("\uE714", "No active session",
            "Choose a window to share or create a private invitation on the viewing PC."));
        idle.Children.Add(RustyUi.Toolbar(Jump("Share", 0), Jump("Receive", 1)));
        summary.Visibility = Visibility.Collapsed;
        summary.Children.Add(Card(Column(Heading("Last session in this window"), lastSession, lastTotals,
            Hint("This summary has no address, pairing code, source name or pictures. It is not saved."),
            ActionButton("Dismiss summary", () =>
            {
                lastSession.Text = "";
                lastTotals.Children.Clear();
                summary.Visibility = Visibility.Collapsed;
                return Task.CompletedTask;
            }))));
        idle.Children.Add(summary);
        pending.Visibility = Visibility.Collapsed;
        AutomationProperties.SetLabeledBy(code, phase);
        challenge.Children.Add(peer);
        challenge.Children.Add(RustyUi.Inset(code));
        challenge.Children.Add(RustyUi.Cells((Hint("Time remaining"), 1.4), (expires, 1)));
        challenge.Children.Add(countdown);
        var compare = Card(Column(RustyUi.Toolbar(busy, phase), challenge, guidance,
            RustyUi.Toolbar(approval, ActionButton("Decline or stop", StopAsync))));
        var details = Card(Column(localRole, localDetail,
            Hint("Capture starts only after both approvals. Windows shows the capture indicator on the sender. Either person can stop."),
            RustyUi.Inset(shortcutHint)));
        details.VerticalAlignment = VerticalAlignment.Top;
        pending.Children.Add(RustyUi.Pair(compare, details, 765, 1.48));
        BuildVideo();
        sessionPage.Children.Add(Page(idle, pending));
        sessionPage.Children.Add(video);
        return sessionPage;
    }

    private void Status(string text)
    {
        Title = running ? $"{text} · Rusty Mirror" : "Rusty Mirror";
        foreach (var (panel, status, hint) in sessionActions)
        {
            panel.Visibility = ShowIf(running);
            status.Content = text;
            hint.Text = shortcut == null ? "Ctrl+Alt+X in Mirror" : "Ctrl+Alt+X anywhere";
            string role = sending ? "Sender" : "Viewer";
            string sourceLabel = sending && source != null ? $"\nSelected source: {source.DisplayName}" : "";
            ToolTipService.SetToolTip(status, $"Open session · {role}{sourceLabel}");
        }
    }

    private void Waiting()
    {
        Status("Connecting");
        idle.Visibility = video.Visibility = challenge.Visibility = approval.Visibility = Visibility.Collapsed;
        pending.Visibility = Visibility.Visible;
        phase.Text = sending ? "Connecting to the invitation…" : "Creating an invitation…";
        peer.Text = expires.Text = "";
        guidance.Text = "Keep Mirror open while the connection is prepared.";
        busy.IsActive = true;
        busy.Visibility = Visibility.Visible;
    }

    private void Pairing(LinkState state)
    {
        if (state.Stage == "Connecting")
        {
            Waiting();
            phase.Text = "Establishing an encrypted link…";
            return;
        }
        bool listening = state.Stage == "Listening";
        Status(listening ? "Invitation open" : "Compare codes");
        busy.IsActive = listening || state.Approved;
        busy.Visibility = ShowIf(busy.IsActive);
        phase.Text = listening ? "Waiting for a sender" : state.Approved ? "Waiting for the other person" : "Compare all six groups";
        peer.Text = listening ? "Enter this invitation on the sender’s Share page:" : $"Connected to {state.Peer}";
        string value = listening ? state.Peer : state.Code;
        if (code.Text != value) code.Text = value;
        challenge.Visibility = Visibility.Visible;
        guidance.Text = listening
            ? "Give this address only to the person you expect. The invitation accepts one connection."
            : "Compare every group in person or on a separate trusted call. Verify the person and the source. Decline if any group differs or the connection is unexpected.";
        expires.Text = state.Remaining is long time ? $"{Math.Max(0, time)} seconds" : "—";
        countdown.Value = Math.Clamp(state.Remaining ?? 0, 0, 120);
        countdown.Visibility = ShowIf(state.Remaining.HasValue);
        AutomationProperties.SetName(countdown, $"Time remaining: {expires.Text}");
        approval.Visibility = ShowIf(!listening && !state.Approved && state.Remaining > 0);
    }

    private bool IsCurrent(long token) => running && !stopping && token == generation;

    private async Task BeginAsync(object request, MirrorPicture? picture)
    {
        if (running || stopping) throw new InvalidOperationException("Stop the current session first.");
        running = true;
        accepted = false;
        options = picture;
        sending = options != null;
        long token = ++generation;
        UpdateForms();
        Waiting();
        GoTo(2);
        try
        {
            localRole.Text = sending ? "Selected source" : "Viewing on this PC";
            localDetail.Text = sending
                ? $"{source?.DisplayName}\n{options?.Quality} · {options?.Fps} fps limit · cursor {(options?.Cursor == true ? "included" : "hidden")}"
                : "One-way picture only. No remote control or audio.";
            approval.Content = ActionButton(sending ? "Codes match · Start sharing" : "Codes match · Accept screen", ApproveAsync, true);
            shortcut = StopShortcut.TryInstall(Hwnd, () => DispatcherQueue.TryEnqueue(async () => await GuardAsync(StopAsync)));
            shortcutHint.Text = shortcut != null ? "Press Ctrl+Alt+X anywhere to stop." : "Focus Mirror and press Ctrl+Alt+X to stop.";
            await RenderAsync(await CallAsync(request), token);
            if (IsCurrent(token)) sessionTimer.Start();
        }
        catch
        {
            if (IsCurrent(token)) await StopAsync();
            throw;
        }
    }

    private async Task ApproveAsync()
    {
        if (connection is not { Stage: "Comparing", Approved: false, Remaining: > 0 } state || approving) return;
        long token = generation;
        if (!await ConfirmAsync("Do all six groups match?",
            $"{state.Code}\n\n" + (sending
                ? $"Share {source?.DisplayName} with {state.Peer} after both approvals? The viewer could record the picture."
                : $"Accept one-way video from {state.Peer} after both approvals?"),
            sending ? "Codes match · Share" : "Codes match · Accept")) return;
        if (!IsCurrent(token) || connection?.Code != state.Code || connection.Remaining is not > 0) return;
        if (sending && (source == null || !SenderVisible()))
        {
            await StopAsync();
            return;
        }
        approving = accepted = true;
        sessionTimer.Stop();
        try
        {
            await RenderAsync(await CallAsync(new { op = "approve", session = state.Session, code = state.Code, confirmed = true }), token);
            if (IsCurrent(token)) sessionTimer.Start();
        }
        catch
        {
            if (IsCurrent(token)) await StopAsync();
            throw;
        }
        finally { approving = false; }
    }

    private async Task PollAsync()
    {
        if (!running || stopping || polling || approving) return;
        if (sending && !SenderVisible())
        {
            await StopAsync();
            return;
        }
        long token = generation;
        polling = true;
        try
        {
            await RenderAsync(await CallAsync(new { op = "state" }), token);
        }
        catch when (!IsCurrent(token)) { }
        catch
        {
            await StopAsync();
            throw;
        }
        finally { polling = false; }
    }

    private async Task RenderAsync(JsonElement reply, long token)
    {
        if (!IsCurrent(token)) return;
        var state = reply.Deserialize<LinkState>(JsonSerializerOptions.Web);
        if (state is not { Active: true } || state.Sending != sending || (connection != null && state.Session != connection.Session))
            throw new IOException("The Mirror connection ended. Start a new invitation to reconnect.");
        bool firstLive = connection?.Stage != "Live";
        connection = state with { Jpeg = null };
        if (state.Stage != "Live")
        {
            if (!firstLive || state.Stage is not ("Connecting" or "Listening" or "Comparing"))
                throw new InvalidDataException("Unexpected session state.");
            sessionTimer.Interval = TimeSpan.FromMilliseconds(250);
            Pairing(state);
            return;
        }
        if (!accepted || !state.Approved) throw new InvalidOperationException("Both people must approve the pairing.");
        if (firstLive)
        {
            Status(sending ? "Sharing now" : "Viewing");
            pending.Visibility = Visibility.Collapsed;
            busy.IsActive = false;
            StartVideo(state.Peer);
            sessionTimer.Interval = TimeSpan.FromMilliseconds(Math.Ceiling(1000d / (options?.Fps ?? 30)));
        }
        UpdateStats(state);
        if (!sending)
        {
            if (state.Jpeg != null) await DisplayAsync(state.Jpeg, token);
            return;
        }
        if (!state.Ready) return;
        if (source == null || options == null || !SenderVisible()) throw new IOException("The source or sender window is unavailable.");
        capture ??= new MirrorCapture(source, options);
        var frame = await capture.ReadAsync();
        if (frame == null || !IsCurrent(token) || !SenderVisible()) return;
        await CallAsync(new { op = "frame", session = state.Session, size = new[] { frame.Width, frame.Height }, jpeg = frame.Jpeg });
        if (IsCurrent(token) && preview.IsOn) await DisplayAsync(frame.Jpeg, token);
    }

    private async Task StopAsync()
    {
        if (!running || stopping) return;
        stopping = true;
        ++generation;
        sessionTimer.Stop();
        try
        {
            Status("Stopping…");
            try
            {
                capture?.Dispose();
                capture = null;
                SetFullscreen(false);
                image.Source = null;
            }
            finally { await CallAsync(new { op = "stop" }); }
            shortcut?.Dispose();
            shortcut = null;
            if (connection is { } ended)
            {
                lastTotals.Children.Clear();
                lastSession.Text = ended.Stage == "Live"
                    ? $"{(ended.Sending ? "Sharing" : "Viewing")} ended at {DateTime.Now:T}."
                    : "Pairing ended before any picture was shared.";
                lastTotals.Visibility = ShowIf(ended.Stage == "Live");
                if (ended.Stage == "Live")
                    lastTotals.Children.Add(RustyUi.Inset(Totals(RustyUi.Cell($"{ended.Frames:N0}", true),
                        RustyUi.Cell(PictureBytes(ended.Bytes), true), RustyUi.Cell(Elapsed(ended), true))));
                summary.Visibility = Visibility.Visible;
            }
            if (sending && connection != null)
            {
                Select(null);
                endpoint.Text = "";
            }
            options = null;
            connection = null;
            running = sending = accepted = busy.IsActive = false;
            pending.Visibility = video.Visibility = Visibility.Collapsed;
            idle.Visibility = Visibility.Visible;
            peer.Text = code.Text = localDetail.Text = liveTitle.Text = "";
            ToolTipService.SetToolTip(liveTitle, null);
            Status("");
            UpdateForms();
        }
        catch
        {
            Status("Retry Stop");
            throw;
        }
        finally { stopping = false; }
    }

    partial void OnPreviewClosed()
    {
        sessionTimer.Stop();
        capture?.Dispose();
        shortcut?.Dispose();
        Select(null);
        image.Source = null;
    }
}
