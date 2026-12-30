using System.Collections.ObjectModel;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Bridgey.ViewModels;

/// <summary>
/// The app's state: trusted devices with their status, devices nearby, the activity list, the send box, pairing and
/// settings. Events from bridgey_core arrive on its thread and are handled on the UI thread.
/// </summary>
public sealed partial class MainViewModel : ObservableObject, IDisposable
{
    /// <summary>At most this many rows in the activity list, newest first.</summary>
    public const int ActivityLimit = 200;
    private static readonly TimeSpan AutomaticQuiet = TimeSpan.FromMilliseconds(300);

    private readonly IBridgeyClient _client;
    private readonly IUiDispatcher _ui;
    private readonly IClipboardService _clipboard;
    private readonly IAlertService _alerts;
    private readonly IFileService _files;
    private readonly Dictionary<string, Dictionary<string, bool>> _remote = new();
    private readonly Dictionary<ulong, ActivityItem> _sending = new();
    /// <summary>File rows by request ID, while their transfer runs.</summary>
    private readonly Dictionary<ulong, ActivityItem> _transfers = new();
    /// <summary>Whole folders going out, by upload ID, with the device each goes to.</summary>
    private readonly Dictionary<string, (ActivityItem Row, string DeviceId)> _folderSends = new();
    private string? _ringingFrom;
    private readonly ILinkOpener? _links;
    private readonly IMediaHost? _media;
    private (string Device, string Url)? _pendingLink;
    /// <summary>Guests' files waiting for an answer, oldest first, and the last text a guest sent.</summary>
    private readonly List<(ulong Transfer, string Device, string Name, long Size)> _guestFiles = new();
    private (string Device, string Text)? _guestText;
    private string _connectState = "off";
    private readonly Dictionary<ulong, ActivityItem> _linksOut = new();
    private string _draft = "";
    private string? _notice;
    private string? _requestId;
    private string _requestName = "";
    private DeviceItem? _target;
    /// <summary>The last text received, so writing it to the clipboard is not sent straight back.</summary>
    private string? _lastReceived;
    private string? _lastAutomatic;
    private CancellationTokenSource? _automatic;

    public ObservableCollection<DeviceItem> Devices { get; } = new();
    public ObservableCollection<NearbyItem> Nearby { get; } = new();
    public ObservableCollection<ActivityItem> Activity { get; } = new();
    public PairingViewModel Pairing { get; }
    public SettingsViewModel Settings { get; }
    public NotificationsViewModel Notifications { get; }
    /// <summary>The phone's conversations (Text messages).</summary>
    public MessagesViewModel Messages { get; }
    /// <summary>The Calls window and the call card.</summary>
    public CallsViewModel Calls { get; }
    /// <summary>The phone's files: browse, download, add files.</summary>
    public PhoneFilesViewModel PhoneFiles { get; }
    /// <summary>Phones' screens in windows on this PC (Show phone screens).</summary>
    public ScreenViewModel Screen { get; }
    /// <summary>Settings that stay the same on this person's devices.</summary>
    public SettingsSyncViewModel Sync { get; }
    /// <summary>The person's own devices on one signed list (Settings > Account).</summary>
    public AccountViewModel Account { get; }
    /// <summary>Self-update; set by the host before the window opens (none in tests that do not need it).</summary>
    public UpdatesViewModel? Updates { get; set; }

    public MainViewModel(IBridgeyClient client, SettingsViewModel settings, IUiDispatcher ui, IClipboardService clipboard, IAlertService alerts, IFileService? files = null,
        IPhoneNotifier? notifier = null, INotificationHistory? history = null, ICompanionAdvertiser? advertiser = null,
        ILinkOpener? links = null, IMediaHost? media = null, Accounts.AccountService? accounts = null, Accounts.IAccountHost? accountHost = null,
        bool? accountsEnabled = null)
    {
        _client = client;
        _ui = ui;
        _clipboard = clipboard;
        _alerts = alerts;
        _files = files ?? new NoFiles();
        _links = links;
        _media = media;
        Settings = settings;
        Pairing = new PairingViewModel(this, client);
        Notifications = new NotificationsViewModel(client, settings, notifier ?? new NoNotifier(), clipboard, history, advertiser, NameOf);
        Messages = new MessagesViewModel(client, NameOf);
        Calls = new CallsViewModel(client, settings, ui, NameOf);
        PhoneFiles = new PhoneFilesViewModel(client, NameOf);
        Screen = new ScreenViewModel(client, NameOf);
        Account = new AccountViewModel(this, client, settings, accounts, accountHost, accountsEnabled);
        Notifications.SmsReply = Messages.ReplyToNotification;
        Activity.CollectionChanged += (_, _) =>
        {
            Raise(nameof(HasActivity));
            Raise(nameof(HasNoActivity));
        };
        Nearby.CollectionChanged += (_, _) =>
        {
            Pairing.NearbyChanged();
            Account.NearbyChanged();
        };
        Settings.ClipboardDefaultChanged += on => Try(() => _client.SetFeature(null, "clipboard", on));
        Settings.FeatureDefaultChanged += (key, on) =>
        {
            Try(() => _client.SetFeature(null, key, on));
            foreach (var d in Devices) UpdateReadiness(d);
        };
        Settings.DeviceNameChanged += name => Try(() => _client.SetDeviceName(name));
        Settings.ReceiveFolderChanged += folder => Try(() => _client.SetReceiveDir(folder));
        client.EventReceived += e => _ui.Post(() => Handle(e));
        foreach (var (key, on) in Settings.FeatureDefaults) Try(() => _client.SetFeature(null, key, on));
        Sync = new SettingsSyncViewModel(client, settings);
        if (Settings.ReceiveFolder.Length > 0) Try(() => _client.SetReceiveDir(Settings.ReceiveFolder));
        Settings.LinksChanged += () => Try(() => _client.SetLinksOpen(Settings.OpenLinksRightAway));
        Try(() => _client.SetLinksOpen(Settings.OpenLinksRightAway));
        Settings.MediaChanged += ApplyMedia;
        if (_media is not null) _media.Changed += state => _ui.Post(() => MediaChanged(state));
        ApplyMedia();
        Settings.ConnectChanged += ApplyConnect;
        ApplyConnect();
        Refresh();
        Settings.CallsChanged += () =>
        {
            foreach (var d in Devices) UpdateReadiness(d);
            Calls.SettingsChanged();
        };
        Settings.PhonebookChanged += () =>
        {
            foreach (var d in Devices) UpdateReadiness(d);
        };
        Settings.KeepConversationsChanged += Messages.Keep;
        if (!Settings.KeepConversations) Messages.Keep(false);
    }

    private void ApplyMedia()
    {
        if (_media is null) return;
        if (Settings.Media) _media.Start();
        else
        {
            _media.Stop();
            Try(() => _client.SetMediaState(null));
        }
    }

    private void MediaChanged(MediaState? state)
    {
        if (!Settings.Media) return;
        Try(() => _client.SetMediaState(state?.ToJson()));
    }

    private void ApplyConnect()
    {
        try { _client.SetConnect(Settings.ConnectAway, Edition.ConnectControlUrl.Length > 0 ? Edition.ConnectControlUrl : null); }
        catch (BridgeyException e)
        {
            // The UDP port or the network refused the node: this PC still works on the local network.
            ConnectState = "unavailable";
            Notice = $"Connect away from home couldn't start. {e.Message}";
        }
    }

    /// <summary>off, disabled (no control service), connecting, unreachable, online, or unavailable.</summary>
    public string ConnectState
    {
        get => _connectState;
        private set
        {
            if (Set(ref _connectState, value)) Raise(nameof(ConnectStatus));
        }
    }

    /// <summary>What Settings > Away from home says about the connection.</summary>
    public string ConnectStatus => _connectState switch
    {
        "online" => "On. Your devices can reach this PC from other networks.",
        "connecting" => "Connecting…",
        "unreachable" => "The Round Robin service can't be reached",
        "disabled" => "On for your private networks only",
        "unavailable" => "Not available on this PC right now",
        _ => "Off",
    };

    /// <summary>A link from a device, waiting for Open or Dismiss.</summary>
    public bool HasPendingLink => _pendingLink is not null;
    public string PendingLinkText => _pendingLink is { } p ? $"{NameOf(p.Device)} sent a link: {p.Url}" : "";

    public void OpenPendingLink()
    {
        if (_pendingLink is not { } p) return;
        if (_links?.Open(p.Url) == false) Notice = "Windows couldn't open the link.";
        ClearPendingLink();
    }

    public void DismissPendingLink() => ClearPendingLink();

    private void ClearPendingLink()
    {
        _pendingLink = null;
        Raise(nameof(HasPendingLink));
        Raise(nameof(PendingLinkText));
    }

    /// <summary>A guest's file, waiting for Accept, Decline or Accept all.</summary>
    public bool HasGuestFile => _guestFiles.Count > 0;
    public string GuestFileText => _guestFiles.Count == 0 ? ""
        : _guestFiles.Count == 1 ? $"{NameOf(_guestFiles[0].Device)} wants to send {_guestFiles[0].Name} ({ActivityItem.Size(_guestFiles[0].Size)})."
        : $"{NameOf(_guestFiles[0].Device)} wants to send {_guestFiles[0].Name} ({ActivityItem.Size(_guestFiles[0].Size)}). {_guestFiles.Count - 1} more waiting.";

    public void AcceptGuestFile() => AnswerGuestFile(true, false);
    public void DeclineGuestFile() => AnswerGuestFile(false, false);
    public void AcceptAllGuestFiles() => AnswerGuestFile(true, true);

    private void AnswerGuestFile(bool accept, bool all)
    {
        if (_guestFiles.Count == 0) return;
        var ask = _guestFiles[0];
        Try(() => _client.AnswerGuestFile(ask.Transfer, accept, all));
        if (all) _guestFiles.RemoveAll(f => f.Device == ask.Device);
        else _guestFiles.RemoveAt(0);
        GuestFilesChanged();
    }

    private void GuestFilesChanged()
    {
        Raise(nameof(HasGuestFile));
        Raise(nameof(GuestFileText));
    }

    /// <summary>Text a guest sent: shown to read, on the clipboard only after Copy.</summary>
    public bool HasGuestText => _guestText is not null;
    public string GuestMessageText => _guestText is { } t ? $"{NameOf(t.Device)}: {(t.Text.Length > 600 ? t.Text[..600] + "…" : t.Text)}" : "";

    public void CopyGuestText()
    {
        if (_guestText is not { } t) return;
        // Not sent back to anyone by Automatic clipboard.
        _lastReceived = t.Text;
        _clipboard.SetText(t.Text);
        DismissGuestText();
    }

    public void DismissGuestText()
    {
        _guestText = null;
        Raise(nameof(HasGuestText));
        Raise(nameof(GuestMessageText));
    }

    internal void SetGuestAcceptAll(DeviceItem device, bool on) => Try(() => _client.AcceptAllFromGuest(device.Id, on));

    internal void ExtendGuest(DeviceItem device) => Try(() => _client.ExtendGuest(device.Id));

    internal void EndGuest(DeviceItem device) => Try(() => _client.EndGuest(device.Id));

    /// <summary>The send box holds a web link and the device takes links: Send link offers it to the phone.</summary>
    public bool CanSendLink => _target is { LinksReady: true } && IsWebLink(_draft);

    public static bool IsWebLink(string text)
    {
        var t = text.Trim();
        return t.Length is > 0 and <= 4096 && !t.Any(char.IsWhiteSpace)
            && Uri.TryCreate(t, UriKind.Absolute, out var uri) && (uri.Scheme == Uri.UriSchemeHttp || uri.Scheme == Uri.UriSchemeHttps)
            && uri.Host.Length > 0 && uri.UserInfo.Length == 0;
    }

    /// <summary>Sends the send box's link to the device, which keeps it for the person to open.</summary>
    public void SendDraftAsLink()
    {
        if (_target is not { } device || !CanSendLink) return;
        var url = _draft.Trim();
        try
        {
            var request = _client.SendLink(device.Id, url);
            var row = new ActivityItem { Direction = ActivityDirection.Sent, Title = $"Link to {device.Name}", Preview = url, Request = request, Status = "Sending" };
            _linksOut[request] = row;
            AddActivity(row);
            Draft = "";
        }
        catch (BridgeyException e) { Notice = e.Message; }
    }

    private async void RunMedia(string device, string requestId, string action, long? value)
    {
        var ok = false;
        if (Settings.Media && _media is not null)
        {
            try { ok = await _media.RunAsync(action, value); }
            catch (Exception) { ok = false; }
        }
        Try(() => _client.MediaResult(device, requestId, ok));
    }

    private sealed class NoNotifier : IPhoneNotifier
    {
        public void Show(NotificationItem item) { }
        public void ShowCode(NotificationItem item, bool copied) { }
        public void Remove(string deviceId, string notificationId) { }
    }

    /// <summary>This PC's activity, sampled every two seconds: phones that show device presence send their alerts to
    /// the device in use. Only whether there was input and how long ago; never keys or apps.</summary>
    public void ReportActivity(uint idleSeconds, bool locked)
    {
        foreach (var d in Devices.Where(d => d.IsGuest)) d.TickGuest(DateTime.UtcNow);
        try { _client.SetPresence(locked ? PresenceState.Locked : PresenceState.Input, idleSeconds); }
        catch (BridgeyException) { }
    }

    private sealed class NoFiles : IFileService
    {
        public void Open(string path) { }
        public void ShowInFolder(string path) { }
    }

    /// <summary>Another device is ringing this PC: a banner with Stop.</summary>
    public bool IsRinging => _ringingFrom is not null;
    public string RingingText => $"{NameOf(_ringingFrom ?? "")} is ringing this PC.";

    /// <summary>The person pressed Stop: the sound ends and the device that rang is told.</summary>
    public void StopRinging()
    {
        if (_ringingFrom is not { } from) return;
        _alerts.StopRinging();
        Try(() => _client.FindStopped(from));
        SetRinging(null);
    }

    private void SetRinging(string? from)
    {
        _ringingFrom = from;
        Raise(nameof(IsRinging));
        Raise(nameof(RingingText));
    }

    public bool HasDevices => Devices.Count > 0;
    public bool HasNoDevices => Devices.Count == 0;
    public bool HasActivity => Activity.Count > 0;
    public bool HasNoActivity => Activity.Count == 0;
    public bool HasConnected => Devices.Any(d => d.IsConnected);

    /// <summary>"Connected to Pixel 9", for the notification area tooltip and the home screen.</summary>
    public string StatusText
    {
        get
        {
            var connected = Devices.Where(d => d.IsConnected).Select(d => d.Name).ToList();
            return connected.Count switch
            {
                0 => Devices.Count == 0 ? "No devices paired" : "No devices connected",
                1 => $"Connected to {connected[0]}",
                _ => $"Connected to {connected.Count} devices",
            };
        }
    }

    /// <summary>Text typed or pasted into the send box.</summary>
    public string Draft
    {
        get => _draft;
        set
        {
            if (!Set(ref _draft, value)) return;
            Raise(nameof(CanSendDraft));
            Raise(nameof(CanSendLink));
        }
    }

    /// <summary>Where the send box sends: the selected connected device.</summary>
    public DeviceItem? Target
    {
        get => _target;
        set
        {
            if (!Set(ref _target, value)) return;
            Raise(nameof(CanSendDraft));
            Raise(nameof(CanSendFiles));
            Raise(nameof(CanSendLink));
        }
    }

    public bool CanSendDraft => _draft.Length > 0 && _target is { IsConnected: true, CanSendText: true };

    /// <summary>A short message about the last thing that went wrong, shown until dismissed.</summary>
    public string? Notice
    {
        get => _notice;
        private set
        {
            if (Set(ref _notice, value)) Raise(nameof(HasNotice));
        }
    }

    public bool HasNotice => _notice is not null;

    public void DismissNotice() => Notice = null;

    /// <summary>Someone asked to pair while pairing was not allowed here.</summary>
    public bool HasPairingRequest => _requestId is not null;
    public string PairingRequestText => $"{_requestName} wants to pair with this PC.";

    public void AllowPairingRequest()
    {
        Try(() => _client.AllowPairing(TimeSpan.FromMinutes(2)));
        _requestId = null;
        Raise(nameof(HasPairingRequest));
    }

    public void DismissPairingRequest()
    {
        _requestId = null;
        Raise(nameof(HasPairingRequest));
    }

    /// <summary>Lets other devices pair with this PC for two minutes (the notification area menu).</summary>
    public void AllowPairing() => Try(() => _client.AllowPairing(TimeSpan.FromMinutes(2)));

    internal void Post(Action action) => _ui.Post(action);

    /// <summary>
    /// A device left the person's list: bridgey_core has forgotten it, and what it was allowed on this PC goes too, so a
    /// device added again starts like a new one.
    /// </summary>
    internal void AccountRemoved(string deviceId)
    {
        ClearAllowances(deviceId);
        Refresh();
    }

    private void ClearAllowances(string deviceId)
    {
        Settings.SetCallsAllowed(deviceId, false);
        foreach (var key in SettingsViewModel.PhonebookKeys) Settings.SetPhonebookAllowed(key, deviceId, false);
    }

    /// <summary>After devices came or went. Never from the list's own event: Home's Send to box would get a selection before
    /// it has heard of the device.</summary>
    private void DevicesChanged()
    {
        Account.DevicesChanged();
        Raise(nameof(HasDevices));
        Raise(nameof(HasNoDevices));
        Raise(nameof(HasConnected));
        Raise(nameof(StatusText));
        if (_target is null || !Devices.Contains(_target) || !_target.IsConnected) Target = Devices.FirstOrDefault(d => d.IsConnected) ?? Devices.FirstOrDefault();
    }

    private string? PlatformOf(string deviceId)
    {
        try { return _client.Snapshot().Devices.FirstOrDefault(d => d.DeviceId == deviceId)?.Platform; }
        catch (BridgeyException) { return null; }
    }

    /// <summary>Reads everything from bridgey_core again (at start and after dropped events).</summary>
    public void Refresh()
    {
        Snapshot snapshot;
        try { snapshot = _client.Snapshot(); }
        catch (BridgeyException) { return; }
        var seen = new HashSet<string>();
        foreach (var d in snapshot.Devices)
        {
            seen.Add(d.DeviceId);
            var item = Find(d.DeviceId) ?? Add(d.DeviceId);
            item.Name = d.Name;
            item.Platform = d.Platform;
            item.IsConnected = d.Connected;
            item.BatteryLevel = d.Battery?.Level;
            item.Charging = d.Battery?.Charging ?? false;
            item.IsRinging = d.Ringing;
            item.Away = d.Away;
            item.OnlyHere = d.AccountScope == "device";
            item.ByLink = d.PairedBy == "invite";
            item.UsualOff = !d.UsualFeatures && d.Platform != "cli";
            item.ShowGuest(d.Guest, DateTime.UtcNow);
            if (d.Remote is not null) _remote[d.DeviceId] = d.Remote;
            UpdateReadiness(item, d.Local);
        }
        foreach (var gone in Devices.Where(d => !seen.Contains(d.Id)).ToList())
        {
            Devices.Remove(gone);
            Messages.Forgotten(gone.Id);
            Calls.Forgotten(gone.Id);
            PhoneFiles.Forgotten(gone.Id);
        }
        if (snapshot.Connect is { } connect) ConnectState = connect.State;
        foreach (var t in snapshot.Transfers.Where(t => t.State is "queued" or "offered" or "sending" or "receiving")) UpdateTransfer(t.Request, t);
        foreach (var w in snapshot.Waiting)
        {
            // Its row may have missed the event that says so; how far it got stays on the bar.
            if (_transfers.TryGetValue(w.Transfer, out var row)) (row.Transfer, row.Status) = (TransferState.Waiting, "Waiting to continue");
            else UpdateTransfer(w.Transfer, new TransferInfo { Request = w.Transfer, DeviceId = w.DeviceId, Name = w.Name, Total = w.Size, State = "waiting" });
        }
        Nearby.Clear();
        foreach (var n in snapshot.Nearby.Where(n => !n.Trusted && n.Host is not null))
            Nearby.Add(new NearbyItem(this) { DeviceId = n.DeviceId, Name = n.Name, Platform = n.Platform, Host = n.Host!, Port = (ushort)(n.Port ?? 0) });
        DevicesChanged();
    }

    private DeviceItem? Find(string id) => Devices.FirstOrDefault(d => d.Id == id);

    private DeviceItem Add(string id)
    {
        var item = new DeviceItem(this, id);
        Devices.Add(item);
        return item;
    }

    private void UpdateReadiness(DeviceItem item, Dictionary<string, bool>? local = null)
    {
        local ??= LocalPolicy(item.Id);
        _remote.TryGetValue(item.Id, out var remote);
        bool On(Dictionary<string, bool>? map, string key) => map is not null && map.TryGetValue(key, out var v) && v;
        if (local is not null)
        {
            item.ShowClipboardAllowed(On(local, "clipboard"));
            item.ShowSwitches(local);
        }
        item.ClipboardReady = item.IsConnected && On(local, "clipboard") && On(remote, "clipboard");
        item.PingReady = item.IsConnected && On(local, "ping") && On(remote, "ping");
        item.FilesReady = item.IsConnected && On(local, "files") && On(remote, "files");
        item.FindReady = item.IsConnected && On(local, "find_device") && On(remote, "find_device");
        item.LinksReady = item.IsConnected && On(local, "links") && On(remote, "links");
        item.MessagesReady = item.IsConnected && item.MayBePhone && On(local, "sms_draft1") && On(remote, "sms_draft1");
        Messages.Readiness(item, item.MessagesReady);
        // Calls: Settings > Calls and this phone allowed; never an agent.
        item.GuestTextReady = item.IsConnected && item.IsGuest && On(local, "guest_draft1") && On(remote, "guest_draft1");
        var calls = Settings.CallsWindow && Settings.IsCallsAllowed(item.Id) && !item.IsGuest;
        // A guest has no switches to set.
        if (local is not null && !item.IsGuest)
            foreach (var key in new[] { "dialer_draft1", "calls" })
                if (On(local, key) != calls) Try(() => _client.SetFeature(item.Id, key, calls));
        item.CallsReady = item.IsConnected && item.MayBePhone && calls && !On(remote, "agent_draft1") && (On(remote, "dialer_draft1") || On(remote, "calls"));
        // Contacts and Call history: each its own switch and phones, never a computer. The library deletes a copy whose key goes off.
        if (local is not null)
            foreach (var key in SettingsViewModel.PhonebookKeys)
            {
                var keep = item.MayBePhone && Settings.IsPhonebookOn(key) && Settings.IsPhonebookAllowed(key, item.Id);
                if (On(local, key) != keep) Try(() => _client.SetFeature(item.Id, key, keep));
            }
        // With the phone away, the Calls page still shows what is kept here.
        var kept = !item.IsConnected && item.MayBePhone && calls && SettingsViewModel.PhonebookKeys.Any(key => Keeps(item.Id, key));
        Calls.Readiness(item, item.CallsReady || kept);
        item.PhoneFilesReady = item.IsConnected && On(local, "files") && On(remote, "files") && On(remote, "files_browse_draft1");
        PhoneFiles.Readiness(item, item.PhoneFilesReady);
        item.ScreenReady = item.IsConnected && item.MayShareScreen && On(local, "screen_draft1") && On(remote, "screen_draft1");
        Screen.Readiness(item, item.ScreenReady);
        if (!(On(local, "battery") && On(remote, "battery"))) item.BatteryLevel = null;
        Raise(nameof(CanSendDraft));
        Raise(nameof(CanSendFiles));
        Raise(nameof(CanSendLink));
    }

    private Dictionary<string, bool>? LocalPolicy(string id)
    {
        try { return _client.Snapshot().Devices.FirstOrDefault(d => d.DeviceId == id)?.Local; }
        catch (BridgeyException) { return null; }
    }

    internal void Handle(BridgeyEvent e)
    {
        // A device joining the person's list shows its code on the Account page.
        if (!Account.HandlePairing(e)) Pairing.Handle(e);
        Account.Handle(e);
        Notifications.Handle(e);
        Messages.Handle(e);
        Calls.Handle(e);
        PhoneFiles.Handle(e);
        Screen.Handle(e);
        switch (e.Kind)
        {
            case BridgeyEventKind.PhoneFiles when e.Name == "upload" && e.Text is not null:
                UpdateFolderSend(e.Text, e.DeviceId);
                break;
            case BridgeyEventKind.DeviceFound when e.Text is not null:
                if (e.DeviceId is not null && (Find(e.DeviceId) is not null || Nearby.Any(n => n.DeviceId == e.DeviceId))) break;
                if (e.DeviceId is null && Nearby.Any(n => n.Host == e.Text)) break;
                Nearby.Add(new NearbyItem(this) { DeviceId = e.DeviceId, Name = e.Name ?? e.Text, Platform = e.Extra, Host = e.Text, Port = (ushort)e.Status });
                break;
            case BridgeyEventKind.DeviceLost:
                foreach (var n in Nearby.Where(n => n.Host == e.Text && (e.DeviceId is null || n.DeviceId == e.DeviceId)).ToList()) Nearby.Remove(n);
                break;
            case BridgeyEventKind.PairingRequest when e.DeviceId is not null:
                if (Pairing.IsCode) break;
                _requestId = e.DeviceId;
                _requestName = e.Name ?? "A device";
                Raise(nameof(PairingRequestText));
                Raise(nameof(HasPairingRequest));
                break;
            case BridgeyEventKind.GuestFile when e.DeviceId is not null:
                _guestFiles.Add((e.Id, e.DeviceId, e.Name ?? "a file", (long)e.Total));
                GuestFilesChanged();
                _alerts.GuestWaiting($"{NameOf(e.DeviceId)} wants to send a file", $"{e.Name}, {ActivityItem.Size((long)e.Total)}");
                break;
            case BridgeyEventKind.GuestText when e.DeviceId is not null && e.Text is not null:
                _guestText = (e.DeviceId, e.Text);
                _alerts.GuestWaiting(NameOf(e.DeviceId), ActivityItem.PreviewOf(e.Text));
                Raise(nameof(HasGuestText));
                Raise(nameof(GuestMessageText));
                AddActivity(new ActivityItem
                {
                    Direction = ActivityDirection.Received,
                    Title = $"Text from {NameOf(e.DeviceId)} (guest)",
                    Preview = Settings.ShowPreviews ? ActivityItem.PreviewOf(e.Text) : "",
                });
                break;
            case BridgeyEventKind.GuestLimit when e.DeviceId is not null:
                Notice = $"{NameOf(e.DeviceId)} reached the guest limit: 2 GB a file, 10 GB in all.";
                break;
            case BridgeyEventKind.GuestEnded when e.DeviceId is not null:
                _guestFiles.RemoveAll(f => f.Device == e.DeviceId);
                GuestFilesChanged();
                AddActivity(new ActivityItem
                {
                    Direction = ActivityDirection.Received,
                    Title = $"Guest link with {e.Name ?? "a device"} ended",
                    Status = e.Status != 0 ? "Ended on the other device" : "",
                });
                Refresh();
                break;
            case BridgeyEventKind.Settings:
                Sync.Handle(e);
                break;
            case BridgeyEventKind.GuestChanged:
            case BridgeyEventKind.TrustChanged:
            case BridgeyEventKind.EventsDropped:
                Refresh();
                break;
            case BridgeyEventKind.Connected when e.DeviceId is not null:
            {
                var item = Find(e.DeviceId) ?? Add(e.DeviceId);
                if (e.Name is not null) item.Name = e.Name;
                // A device paired by address can say what it is only now; until then it is listed as a possible phone.
                if (string.IsNullOrEmpty(item.Platform)) item.Platform = PlatformOf(e.DeviceId);
                item.IsConnected = true;
                foreach (var n in Nearby.Where(n => n.DeviceId == e.DeviceId).ToList()) Nearby.Remove(n);
                UpdateReadiness(item);
                DevicesChanged();
                break;
            }
            case BridgeyEventKind.Disconnected when e.DeviceId is not null:
            {
                if (Find(e.DeviceId) is { } item)
                {
                    item.IsConnected = false;
                    item.BatteryLevel = null;
                    _remote.Remove(e.DeviceId);
                    UpdateReadiness(item);
                }
                if (_ringingFrom == e.DeviceId)
                {
                    _alerts.StopRinging();
                    SetRinging(null);
                }
                DevicesChanged();
                break;
            }
            case BridgeyEventKind.Transfer when TransferInfo.Parse(e.Text) is { } transfer:
                UpdateTransfer(e.Id, transfer);
                break;
            case BridgeyEventKind.Battery when e.DeviceId is not null:
                if (Find(e.DeviceId) is { } battery)
                {
                    battery.Charging = e.Id != 0;
                    battery.BatteryLevel = Math.Clamp(e.Status, 0, 100);
                }
                break;
            case BridgeyEventKind.FindRequested when e.DeviceId is not null:
                if (e.Status != 0)
                {
                    SetRinging(e.DeviceId);
                    _alerts.StartRinging(NameOf(e.DeviceId));
                }
                else if (_ringingFrom == e.DeviceId)
                {
                    // Stopped from the other device; it has its answer already.
                    _alerts.StopRinging();
                    SetRinging(null);
                }
                break;
            case BridgeyEventKind.FindState when e.DeviceId is not null:
                if (Find(e.DeviceId) is { } ringing) ringing.IsRinging = e.Status != 0;
                break;
            case BridgeyEventKind.Link when e.DeviceId is not null && e.Text is not null:
                if (e.Status != 0)
                {
                    var opened = _links?.Open(e.Text) != false;
                    AddActivity(new ActivityItem { Direction = ActivityDirection.Received, Title = $"Link from {NameOf(e.DeviceId)}", Preview = e.Text, Status = opened ? "" : "Couldn't open" });
                }
                else
                {
                    _pendingLink = (e.DeviceId, e.Text);
                    Raise(nameof(HasPendingLink));
                    Raise(nameof(PendingLinkText));
                    AddActivity(new ActivityItem { Direction = ActivityDirection.Received, Title = $"Link from {NameOf(e.DeviceId)}", Preview = e.Text });
                }
                break;
            case BridgeyEventKind.LinkSent:
                BrowserLinkAnswered(e);
                if (_linksOut.Remove(e.Id, out var linkRow))
                    linkRow.Status = (SendStatus)e.Status switch
                    {
                        SendStatus.Delivered => "",
                        SendStatus.Rejected => "Declined: links are off there",
                        SendStatus.TimedOut => "No answer",
                        _ => "Not delivered",
                    };
                break;
            case BridgeyEventKind.MediaCommand when e.DeviceId is not null && e.Text is not null && e.Name is not null:
                RunMedia(e.DeviceId, e.Text, e.Name, e.Id != 0 ? e.Status : null);
                break;
            case BridgeyEventKind.ConnectState when e.Text is not null:
                ConnectState = e.Text;
                break;
            case BridgeyEventKind.Features when e.DeviceId is not null:
            {
                var local = Parse(e.Text);
                if (Parse(e.Extra) is { } remote) _remote[e.DeviceId] = remote;
                if (Find(e.DeviceId) is { } item) UpdateReadiness(item, local);
                break;
            }
            case BridgeyEventKind.Clipboard when e.DeviceId is not null && e.Text is not null:
            {
                _lastReceived = e.Text;
                _clipboard.SetText(e.Text);
                AddActivity(new ActivityItem
                {
                    Direction = ActivityDirection.Received,
                    Title = $"Text from {NameOf(e.DeviceId)}",
                    Preview = Settings.ShowPreviews ? ActivityItem.PreviewOf(e.Text) : "",
                });
                break;
            }
            case BridgeyEventKind.ClipboardSent:
                if (_sending.Remove(e.Id, out var row))
                    row.Status = (SendStatus)e.Status switch
                    {
                        SendStatus.Delivered => "",
                        SendStatus.Rejected => "Clipboard is off on that device",
                        SendStatus.TimedOut => "No answer",
                        _ => "Not delivered",
                    };
                break;
            case BridgeyEventKind.Ping when e.DeviceId is not null:
                _alerts.Ping(NameOf(e.DeviceId));
                break;
            case BridgeyEventKind.PingResult:
                if ((SendStatus)e.Status != SendStatus.Delivered) Notice = "The ping wasn't answered.";
                break;
            case BridgeyEventKind.Error when e.Text is not null:
                Notice = e.Text;
                break;
        }
    }

    private static Dictionary<string, bool>? Parse(string? json)
    {
        if (string.IsNullOrEmpty(json)) return null;
        try { return JsonSerializer.Deserialize(json, BridgeyJson.Default.DictionaryStringBoolean); }
        catch (JsonException) { return null; }
    }

    private string NameOf(string deviceId) => Find(deviceId)?.Name ?? "a device";

    private void AddActivity(ActivityItem item)
    {
        Activity.Insert(0, item);
        while (Activity.Count > ActivityLimit) Activity.RemoveAt(Activity.Count - 1);
    }

    /// <summary>Sends text to one device's clipboard and records it in the activity list.</summary>
    public bool SendText(DeviceItem device, string text, bool automatic = false)
    {
        if (string.IsNullOrEmpty(text)) return false;
        try
        {
            // Automatic clipboard never reaches a guest: this is only what the person sends themselves.
            if (automatic && device.IsGuest) return false;
            var request = device.IsGuest ? _client.SendGuestText(device.Id, text) : _client.SendClipboard(device.Id, text);
            var row = new ActivityItem
            {
                Direction = ActivityDirection.Sent,
                Title = automatic ? $"Text to {device.Name}, automatically" : $"Text to {device.Name}",
                Preview = Settings.ShowPreviews ? ActivityItem.PreviewOf(text) : "",
                Request = request,
                Status = "Sending",
            };
            _sending[request] = row;
            AddActivity(row);
            return true;
        }
        catch (BridgeyException e)
        {
            Notice = e.Message;
            return false;
        }
    }

    public void SendDraft()
    {
        if (_target is null || !SendText(_target, _draft)) return;
        Draft = "";
    }

    /// <summary>The host reads the Windows clipboard and answers with <see cref="SendClipboardText"/>.</summary>
    public event Action<DeviceItem>? ClipboardRequested;

    internal void RequestSendClipboard(DeviceItem device) => ClipboardRequested?.Invoke(device);

    public void SendClipboardText(DeviceItem device, string? text)
    {
        if (string.IsNullOrEmpty(text))
        {
            Notice = "The clipboard has no text to send.";
            return;
        }
        SendText(device, text);
    }

    internal void SetDeviceClipboard(DeviceItem device, bool on)
    {
        Try(() => _client.SetFeature(device.Id, "clipboard", on));
        UpdateReadiness(device);
        Account.ShareOwn();
    }

    /// <summary>Settings > Calls: whether this PC may call through the device.</summary>
    internal void SetCallsAllowed(DeviceItem device, bool on)
    {
        Settings.SetCallsAllowed(device.Id, on);
        UpdateReadiness(device);
    }

    /// <summary>bridgey_core has a copy of this phone's contacts or call history.</summary>
    private bool Keeps(string deviceId, string key)
    {
        try
        {
            var state = JsonNode.Parse(_client.Phone(PhoneArea.Phonebook, deviceId, """{"op":"state"}"""));
            return MessagesViewModel.Bool(state?[key == SettingsViewModel.ContactsKey ? "contacts" : "history"]?["kept"]);
        }
        catch (Exception e) when (e is BridgeyException or JsonException) { return false; }
    }

    internal void SetDeviceFeature(string deviceId, string key, bool on)
    {
        if (SettingsViewModel.PhonebookKeys.Contains(key) && Find(deviceId) is { } source)
        {
            source.AllowPhonebook(key, on);
            return;
        }
        if (key == "dialer_draft1" && Find(deviceId) is { } phone)
        {
            phone.CallsAllowed = on;
            return;
        }
        Try(() => _client.SetFeature(deviceId, key, on));
        // Phone screen: seeing it and controlling it go together, as the Mac's Show phone screens does.
        if (key == "screen_draft1") Try(() => _client.SetFeature(deviceId, "phone_control_draft1", on));
        if (Find(deviceId) is { } device)
        {
            if (key == "clipboard") device.ShowClipboardAllowed(on);
            UpdateReadiness(device);
        }
        Account.ShareOwn();
    }

    internal void Ping(DeviceItem device) => Try(() => _client.Ping(device.Id));

    /// <summary>Rings the device until someone stops it, or stops it.</summary>
    internal void Ring(DeviceItem device) => Try(() => _client.Find(device.Id, !device.IsRinging));

    /// <summary>The send bar's device can take files.</summary>
    public bool CanSendFiles => _target is { FilesReady: true };

    /// <summary>The host shows a file picker and answers with <see cref="SendFiles"/>.</summary>
    public event Action<DeviceItem>? FilesRequested;

    internal void RequestSendFiles(DeviceItem device) => FilesRequested?.Invoke(device);

    /// <summary>The host shows a folder picker and answers with <see cref="SendFiles"/>.</summary>
    public event Action<DeviceItem>? FolderRequested;

    internal void RequestSendFolder(DeviceItem device) => FolderRequested?.Invoke(device);

    /// <summary>Files from Explorer's Send to, or dropped on the window: which device takes them is asked for when more
    /// than one could.</summary>
    public event Action<IReadOnlyList<string>, IReadOnlyList<DeviceItem>>? ChooseDeviceForFiles;

    /// <summary>Files from outside the window (Send to): straight to the one device that can take them, else asked.</summary>
    public void SendFilesFromShell(IReadOnlyList<string> paths)
    {
        if (paths.Count == 0) return;
        var ready = Devices.Where(d => d.FilesReady).ToList();
        switch (ready.Count)
        {
            case 0:
                Notice = Devices.Count == 0 ? "Pair a device first, then send files to it." : "Connect a device with Files on to send files.";
                break;
            case 1:
                SendFiles(ready[0], paths);
                break;
            default:
                ChooseDeviceForFiles?.Invoke(paths, ready);
                break;
        }
    }

    /// <summary>Queues files and folders for one device; each file and each folder gets a row in Activity.</summary>
    public void SendFiles(DeviceItem device, IEnumerable<string> paths)
    {
        foreach (var path in paths)
        {
            if (Directory.Exists(path))
            {
                if (device.IsGuest)
                {
                    Notice = "Guests take files, not folders.";
                    continue;
                }
                SendFolder(device, path);
                continue;
            }
            try
            {
                var request = _client.SendFile(device.Id, path);
                if (!_transfers.ContainsKey(request))
                {
                    var row = NewTransferRow(request, ActivityDirection.Sent, $"{FileName(path)} to {device.Name}");
                    row.Transfer = TransferState.Queued;
                    row.Status = "Waiting";
                }
            }
            catch (BridgeyException e)
            {
                Notice = e.Code switch
                {
                    BridgeyException.FeatureOff => $"Files is off on {device.Name} or on this PC.",
                    BridgeyException.TooLarge => TooLarge(device.Id),
                    BridgeyException.InvalidArgument => $"Bridgey can't send {FileName(path)}.",
                    BridgeyException.Io => $"Bridgey can't read {FileName(path)}.",
                    _ => e.Message,
                };
            }
        }
    }

    /// <summary>
    /// A whole folder, with its subfolders (empty ones too): one row in Activity. Where it lands is the receiving
    /// device's choice (its folder setting), as from a Mac. Folders to one device go one after another.
    /// </summary>
    private void SendFolder(DeviceItem device, string path)
    {
        JsonNode? answer = null;
        try { answer = JsonNode.Parse(_client.Phone(PhoneArea.PhoneFiles, device.Id, new JsonObject { ["op"] = "send_folder", ["path"] = path }.ToJsonString())); }
        catch (Exception e) when (e is BridgeyException or JsonException) { }
        if (Text(answer?["uploadId"]) is not { } id)
        {
            Notice = Text(answer?["error"]) switch
            {
                "feature_off" => $"{device.Name} can't take folders. Turn Files on there, or update Bridgey on it.",
                "not_connected" => $"{device.Name} isn't connected.",
                _ => $"Bridgey can't read {FileName(path)}.",
            };
            return;
        }
        var row = new ActivityItem { Direction = ActivityDirection.Sent, Title = $"{FileName(path)} to {device.Name}", Owner = this, FolderUpload = id };
        row.Transfer = TransferState.Queued;
        row.Status = "Waiting";
        _folderSends[id] = (row, device.Id);
        AddActivity(row);
    }

    /// <summary>A folder's progress and outcome (PhoneFiles `upload` events; Phone files' own uploads are not ours).</summary>
    private void UpdateFolderSend(string json, string? from)
    {
        JsonNode? d;
        try { d = JsonNode.Parse(json); }
        catch (JsonException) { return; }
        if (Text(d?["uploadId"]) is not { } id) return;
        if (!_folderSends.TryGetValue(id, out var send))
        {
            // One the last run of Bridgey was sending. Phone files shows its own uploads (they name a destination).
            if (Text(d!["state"]) != "paused" || d["destination"] is not null || from is null || Text(d["rootName"]) is not { } root) return;
            send = (new ActivityItem { Direction = ActivityDirection.Sent, Title = $"{root} to {NameOf(from)}", Owner = this, FolderUpload = id }, from);
            _folderSends[id] = send;
            AddActivity(send.Item1);
        }
        var (row, deviceId) = send;
        var device = NameOf(deviceId);
        long Num(string key) => d![key] is JsonValue v && v.TryGetValue<long>(out var n) ? n : 0;
        var failedThere = d!["result"]?["failedCount"] is JsonValue f && f.TryGetValue<long>(out var count) ? count : 0;
        var (bytes, total, failed) = (Num("bytes"), Num("total"), Math.Max(Num("failed"), failedThere));
        switch (Text(d!["state"]))
        {
            case "queued":
                row.Status = "Waiting";
                break;
            case "hashing":
                row.Status = "Getting ready";
                break;
            case "offered" or "waiting":
                row.Transfer = TransferState.Offered;
                row.Status = $"Waiting for {device}";
                break;
            case "sending" or "finishing":
                row.Transfer = TransferState.Sending;
                row.Progress = total > 0 ? Math.Round(100.0 * bytes / total, 1) : 0;
                // Until something moves: how much was there already.
                row.Status = Num("already") > 0 && bytes == Num("already") ? $"Continuing from {ActivityItem.Size(bytes)}" : $"{Num("filesDone")} of {Num("files")} files, {ActivityItem.Size(bytes)} of {ActivityItem.Size(total)}";
                break;
            case "done":
                row.Transfer = TransferState.Done;
                row.Progress = 100;
                row.Status = "";
                break;
            case "incomplete":
                row.Transfer = TransferState.Done;
                row.Status = failed == 1 ? "1 file wasn't sent" : failed > 1 ? $"{failed} files weren't sent" : "Some files weren't sent";
                break;
            case "cancelled":
                row.Transfer = TransferState.Cancelled;
                row.Status = "Cancelled";
                break;
            case "paused":
                row.Transfer = TransferState.Waiting;
                row.Status = "Waiting to continue";
                break;
            case "interrupted":
                row.Transfer = TransferState.Interrupted;
                row.Status = "The connection dropped";
                break;
            default:
                row.Transfer = TransferState.Failed;
                row.Status = Text(d["error"]) switch
                {
                    "policy" or "read_only" => $"Files is off on {device}",
                    "insufficient_space" => $"Not enough space on {device}",
                    "limit_exceeded" => "Too big: folders go up to 10,000 files and 2,000 folders",
                    "busy" => $"{device} is receiving another folder",
                    "timeout" or "declined" => $"Not accepted on {device}",
                    "unreadable" or "not_found" => "Bridgey can't read this folder",
                    "expired" => "Waited 24 hours",
                    _ => "Not sent",
                };
                break;
        }
        if (row.Transfer is TransferState.Done or TransferState.Cancelled or TransferState.Failed or TransferState.Interrupted) _folderSends.Remove(id);
    }

    private static string? Text(JsonNode? node) => node is JsonValue v && v.TryGetValue<string>(out var s) ? s : null;

    /// <summary>
    /// A file over a device's limit: 10 GB, or 256 GB while the device shows files_large_draft1 (the session client
    /// checks it before reading the file, and only offers that much on a protocol 2 session).
    /// </summary>
    internal string TooLarge(string deviceId) =>
        $"Too large: Bridgey sends files up to {(_remote.TryGetValue(deviceId, out var remote) && remote.GetValueOrDefault(LargeFilesKey) ? 256 : 10)} GB";

    private const string LargeFilesKey = "files_large_draft1";

    /// <summary>The last part of a path, with either separator (the same on Windows; the tests also run on Linux).</summary>
    private static string FileName(string path) => path.Split('\\', '/').LastOrDefault(p => p.Length > 0) ?? path;

    private ActivityItem NewTransferRow(ulong request, ActivityDirection direction, string title)
    {
        var row = new ActivityItem { Direction = direction, Title = title, Request = request, Owner = this };
        _transfers[request] = row;
        AddActivity(row);
        return row;
    }

    private void UpdateTransfer(ulong request, TransferInfo t)
    {
        var device = NameOf(t.DeviceId);
        // A guest's file that was accepted, or gave up waiting: its question goes.
        if (_guestFiles.RemoveAll(f => f.Transfer == request) > 0) GuestFilesChanged();
        // A file refused before it started (no room) still gets a row saying so.
        var row = _transfers.TryGetValue(request, out var known) ? known
            : NewTransferRow(request, t.Incoming ? ActivityDirection.Received : ActivityDirection.Sent, t.Incoming ? $"{t.Name} from {device}" : $"{t.Name} to {device}");
        if (!Enum.TryParse<TransferState>(t.State, true, out var state)) return;
        row.Transfer = state;
        row.Progress = t.Total > 0 ? Math.Round(100.0 * t.Bytes / t.Total, 1) : 0;
        row.Status = t.Reason == "too_large" && state == TransferState.Failed ? TooLarge(t.DeviceId) : TransferStatus(t, state, device);
        if (state == TransferState.Done && t.Incoming)
        {
            row.Title = $"{t.Name} from {device}";
            row.Path = t.Path;
        }
        if (state is TransferState.Done or TransferState.Rejected or TransferState.Cancelled or TransferState.Failed or TransferState.Interrupted)
        {
            _transfers.Remove(request);
            if (state == TransferState.Done && t.Incoming && t.Path is { } path) _alerts.FileReceived(device, t.Name, path);
        }
    }

    /// <summary>What a file row says under its name.</summary>
    internal static string TransferStatus(TransferInfo t, TransferState state, string device) => state switch
    {
        TransferState.Queued => "Waiting",
        TransferState.Offered => $"Waiting for {device}",
        TransferState.Sending or TransferState.Receiving when t.Rate > 0 => $"{ActivityItem.Size(t.Bytes)} of {ActivityItem.Size(t.Total)}, {ActivityItem.Size(t.Rate)}/s",
        TransferState.Sending or TransferState.Receiving => $"{ActivityItem.Size(t.Bytes)} of {ActivityItem.Size(t.Total)}",
        TransferState.Done => "",
        TransferState.Rejected => $"Files is off on {device}",
        TransferState.Cancelled => t.Reason switch
        {
            "cancelled_remote" => $"Cancelled on {device}",
            "declined" => "Declined",
            "declined_remote" => $"Declined on {device}",
            "not_answered" => "Not accepted in time",
            "guest_ended" => "The guest link ended",
            _ => "Cancelled",
        },
        TransferState.Interrupted => "The connection dropped",
        TransferState.Waiting => "Waiting to continue",
        _ => t.Reason switch
        {
            "hash_mismatch" or "size_mismatch" or "invalid_chunk" or "not_verified" => "The file didn't arrive intact",
            "no_space" => "Not enough free space",
            "guest_limit" => "Over the guest limit",
            "write_failed" => "Bridgey couldn't save the file",
            "read_failed" or "unreadable" => "Bridgey couldn't read the file",
            "file_changed" or "changed" => "The file changed while Bridgey was reading it. Try again when it has finished.",
            "too_large" => "Too large: Bridgey sends files up to 10 GB",
            "expired" => "Waited 24 hours",
            "stalled" or "no_answer" or "no_confirmation" => $"No answer from {device}",
            _ => t.Incoming ? "Not received" : "Not sent",
        },
    };

    internal void RetryTransfer(ActivityItem row)
    {
        if (row.FolderUpload is { } id)
        {
            if (_folderSends.TryGetValue(id, out var send))
                Try(() => _client.Phone(PhoneArea.PhoneFiles, send.DeviceId, new JsonObject { ["op"] = "retry_upload", ["uploadId"] = id }.ToJsonString()));
            return;
        }
        Try(() => _client.RetryTransfer(row.Request));
    }

    internal void CancelTransfer(ActivityItem row)
    {
        if (row.FolderUpload is { } id)
        {
            if (_folderSends.TryGetValue(id, out var send))
                Try(() => _client.Phone(PhoneArea.PhoneFiles, send.DeviceId, new JsonObject { ["op"] = "cancel_upload", ["uploadId"] = id }.ToJsonString()));
            return;
        }
        Try(() => _client.CancelTransfer(row.Request));
    }

    internal void OpenFile(ActivityItem row)
    {
        if (row.Path is { } path) _files.Open(path);
    }

    internal void ShowFileInFolder(ActivityItem row)
    {
        if (row.Path is { } path) _files.ShowInFolder(path);
    }

    /// <summary>Everything is off for a device paired by an invite until this, or its own switches.</summary>
    internal void UsualFeatures(DeviceItem device)
    {
        Try(() => _client.Invite(new System.Text.Json.Nodes.JsonObject { ["op"] = "usual", ["deviceId"] = device.Id }.ToJsonString()));
        Refresh();
    }

    internal void Forget(DeviceItem device)
    {
        Try(() => _client.Forget(device.Id));
        Devices.Remove(device);
        DevicesChanged();
        Messages.Forgotten(device.Id);
        Calls.Forgotten(device.Id);
        if (!device.IsGuest)
            ClearAllowances(device.Id);
        PhoneFiles.Forgotten(device.Id);
    }

    /// <summary>
    /// Something was copied on this PC. With Automatic clipboard on, it goes to every connected device once the
    /// clipboard has been still for 300 ms. Text marked private by its app, empty text and text this PC just
    /// received are never sent.
    /// </summary>
    public void LocalCopy(string? text, bool privateContent)
    {
        if (!Settings.AutomaticClipboard || privateContent || string.IsNullOrEmpty(text)) return;
        if (text == _lastReceived || text == _lastAutomatic) return;
        // An invite's link is its secret for ten minutes: never sent on, however it was copied.
        if (text.Contains("bridgey://pair#", StringComparison.Ordinal)) return;
        if (System.Text.Encoding.UTF8.GetByteCount(text) > 32_768) return;
        _automatic?.Cancel();
        var cts = _automatic = new CancellationTokenSource();
        _ = Task.Delay(AutomaticQuiet, cts.Token).ContinueWith(t =>
        {
            if (t.IsCanceled) return;
            _ui.Post(() =>
            {
                if (cts.IsCancellationRequested) return;
                _lastAutomatic = text;
                foreach (var d in Devices.Where(d => d.ClipboardReady)) SendText(d, text, automatic: true);
            });
        }, TaskScheduler.Default);
    }

    private void Try(Action action)
    {
        try { action(); }
        catch (BridgeyException e) { Notice = e.Message; }
    }

    public void Dispose()
    {
        _automatic?.Cancel();
        _client.Dispose();
    }
}
