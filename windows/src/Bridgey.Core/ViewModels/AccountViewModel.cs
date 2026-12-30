using System.Collections.ObjectModel;
using System.Text.Json;
using System.Text.Json.Nodes;
using Bridgey.Accounts;
using Read = Bridgey.Accounts.AccountService;

namespace Bridgey.ViewModels;

/// <summary>
/// The Account page: a person's own devices on one signed list, with an account or with Tailscale alone. bridgey_core
/// holds the list, makes and checks every signature, and changes the pairings; this asks the person, unlocks, and
/// carries the locked box and the approval requests to the service. Nothing here decides whom to trust.
/// </summary>
public sealed partial class AccountViewModel : ObservableObject
{
    private static readonly TimeSpan PollEvery = TimeSpan.FromSeconds(3);
    /// <summary>How long the other device's person has for the choice after the code.</summary>
    private static readonly TimeSpan AnswerWithin = TimeSpan.FromMinutes(3);
    private static readonly TimeSpan TailscaleWithin = TimeSpan.FromMinutes(10);
    /// <summary>bridgey_core keeps a yes for two minutes, for a device that has not asked to join yet.</summary>
    private static readonly TimeSpan AskWithin = TimeSpan.FromMinutes(2.5);

    private readonly MainViewModel _owner;
    private readonly IBridgeyClient _client;
    private readonly SettingsViewModel _settings;
    private readonly AccountService? _service;
    private readonly IAccountHost? _host;
    private readonly AccountBox? _box;

    private JsonNode? _status;
    private List<Member> _members = [];
    private SignInOptions _options = new(true, true, 1);
    private AccountCard? _card;
    /// <summary>Questions from other devices, oldest first; each waits until the person's own step is done.</summary>
    private readonly List<(string Id, AccountCard Card)> _asks = [];
    private string _email = "";
    private string _password = "";
    private string _error = "";
    private bool _working;
    private bool _signingIn;
    private bool _restoring;
    private bool _boxGone;
    private bool _wentBack;
    private bool _conflict;
    private string _home = "";
    /// <summary>Requests at the service among the questions.</summary>
    private readonly HashSet<string> _requests = [];
    /// <summary>Paired devices that the list knows by another key.</summary>
    private readonly List<string> _differs = [];
    /// <summary>The person's own devices on Tailscale that are not paired with this PC.</summary>
    private List<Place> _onTailscale = [];
    /// <summary>Why the list can't be brought up to date, when waiting will not help.</summary>
    private string _trouble = "";
    private bool _writeDue;
    private bool _syncing;
    private int _minutes;

    private Joining? _joining;
    private Adding? _adding;
    /// <summary>Approved before its request to join arrived; bridgey_core says when it did.</summary>
    private Adding? _queued;

    private sealed record Place(string Name, string? Platform, string Host, ushort Port);

    private sealed record Member(string Id, string Name, string? Platform, string Entry, long AddedAt, bool Self);

    /// <summary>This PC is on its way to a list.</summary>
    private sealed class Joining(string via)
    {
        public readonly string Via = via;
        public readonly CancellationTokenSource Cancel = new();
        public ulong? Pairing;
        /// <summary>The invite in the request, still good while another way is tried.</summary>
        public ulong? Invite;
        public string? Approval;
        /// <summary>The device whose code is on the screen, and from then on the one bridgey_core listens to.</summary>
        public string? With;
    }

    /// <summary>A device being added on this PC: from the yes, or the code, until bridgey_core has signed.</summary>
    private sealed class Adding
    {
        public ulong Pairing;
        public string DeviceId = "";
        public string Name = "";
        public string Scope = "all";
    }

    internal AccountViewModel(MainViewModel owner, IBridgeyClient client, SettingsViewModel settings, AccountService? service, IAccountHost? host, bool? enabled = null)
    {
        _owner = owner;
        _client = client;
        _settings = settings;
        _service = service;
        _host = host;
        Enabled = enabled ?? Edition.AccountsEnabled;
        if (!Enabled) return;
        settings.MutedAppsChanged += ShareApps;
        if (service is null) return;
        _box = new AccountBox(Core, service);
        service.Ended += () => owner.Post(() =>
        {
            _box.Reset();
            SignInEnded(true);
            Changed();
        });
    }

    /// <summary>This build has accounts and Continue with Tailscale (ACCOUNTS_ENABLED). Without them nothing here runs and nothing shows.</summary>
    public bool Enabled { get; }

    /// <summary>Once the app is up: what bridgey_core has, and the box when there is an account.</summary>
    public void Start()
    {
        if (!Enabled) return;
        Refresh();
        if (HasServices) _ = LoadOptionsAsync();
        // Bridgey was closed on the way to a list: a check by a computer still counts, anything else starts again.
        if (State == "waiting") WaitForCheck();
        else if (State == "joining") Core(new JsonObject { ["op"] = "join.cancel" });
        if (IsOn) _ = SyncAsync(false);
    }

    /// <summary>The page came on screen: devices on Tailscale are looked for only then.</summary>
    public void Opened()
    {
        if (!Enabled) return;
        if (IsOn && Uses("tailscale")) Core(new JsonObject { ["op"] = "tailscale" });
    }

    private void SignInEnded(bool ended)
    {
        if (_settings.Values.AccountSignInEnded == ended) return;
        _settings.Values.AccountSignInEnded = ended;
        _settings.Save();
    }

    // What the page shows

    public bool HasServices => _service?.Available == true;
    public bool SignedIn => _service?.SignedIn == true;
    private string State => Read.Text(_status?["state"]) ?? "off";
    public bool IsOn => State == "on";
    private bool Uses(string way) => _status?["via"] is JsonArray ways && ways.Any(w => Read.Text(w) == way);
    private bool ByAccount => Uses("account");
    private string Recovery => Read.Text(_status?["recovery"]) ?? "none";

    public AccountCard Card => _card ?? (_asks.Count > 0 ? _asks[0].Card : AccountCard.None);
    public bool ShowsCard => _card is not null || _asks.Count > 0;
    public bool ShowsManage => !ShowsCard && !_signingIn && State is "on" or "device";
    public bool ShowsTurnOn => !ShowsCard && !ShowsManage;

    public string TurnOnTitle => State switch
    {
        _ when _signingIn => "Sign in",
        "removed" => "This PC was removed from your devices",
        "reset" => "Your list of devices was started again",
        _ => _restoring ? "Restore this PC" : "Get your devices back on a new phone",
    };

    /// <summary>Signed in, and this PC is on no list yet.</summary>
    public bool ShowsContinue => SignedIn && !_signingIn;
    public string ContinueText => $"Continue as {_service?.Email}";
    public bool ShowsBrowser => HasServices && _options.Google && !ShowsContinue;
    public bool ShowsEmail => HasServices && !ShowsContinue;
    /// <summary>Not while signing in to an account this PC is already listed on.</summary>
    public bool ShowsTailscale => !_signingIn;
    public bool CanCreate => ShowsEmail && _options.SignUp && !_signingIn && !_restoring;
    public bool ShowsSignIn => ShowsEmail && !CanCreate;
    public bool CanGoBack => _signingIn || _restoring;
    public bool Ready => !_working;

    public string Email
    {
        get => _email;
        set
        {
            if (Set(ref _email, value ?? "")) Error = "";
        }
    }

    public string Password
    {
        get => _password;
        set
        {
            if (Set(ref _password, value ?? "")) Error = "";
        }
    }

    /// <summary>What is wrong with the form, under it.</summary>
    public string Error
    {
        get => _error;
        private set
        {
            if (Set(ref _error, value)) Raise(nameof(HasError));
        }
    }

    public bool HasError => _error.Length > 0;

    public string ManageTitle => SignedIn && _service!.Email.Length > 0 ? _service.Email : State == "device" ? "Trusted by one device only" : ByAccount ? "Your devices" : "Your devices on Tailscale";
    public ObservableCollection<AccountDevice> Devices { get; } = [];
    public ObservableCollection<AccountNotice> Notices { get; } = [];
    public bool CanMakeKey => IsOn && ByAccount;
    public bool CanSignIn => IsOn && HasServices && !SignedIn;
    public string SignInText => ByAccount ? "Sign in" : "Add an account";

    /// <summary>One line on Home while something about the account waits for the person.</summary>
    public string HomeText => _asks.Count > 0 ? _asks[0].Card.Title : _card is null ? _home : "";
    public bool HasHomeText => HomeText.Length > 0;

    private void Changed()
    {
        Rebuild();
        // Every binding of the page follows the state.
        Raise("");
    }

    private void Show(AccountCard? card)
    {
        _card = card;
        Changed();
    }

    /// <summary>Rows are replaced only when they read differently, so a focused button keeps its focus.</summary>
    private static void Fill<T>(ObservableCollection<T> rows, List<T> now, Func<T, string> reads)
    {
        if (rows.Select(reads).SequenceEqual(now.Select(reads))) return;
        rows.Clear();
        foreach (var row in now) rows.Add(row);
    }

    private void Rebuild()
    {
        var devices = new List<AccountDevice>();
        foreach (var m in _members)
        {
            var paired = _owner.Devices.FirstOrDefault(d => d.Id == m.Id);
            var detail = m.Self ? "This PC" : paired?.IsConnected == true ? "Connected" : m.AddedAt > 0 ? $"Added {AccountText.Date(m.AddedAt)}" : "";
            devices.Add(new AccountDevice(m.Id, paired?.Name is { Length: > 0 } name ? name : m.Name, detail, AccountText.Glyph(m.Platform), m.Self ? null : () => Run(() => RemoveAsync(m.Id, m.Name)), "", null));
        }
        if (IsOn)
            foreach (var d in MayAdd())
            {
                var here = _settings.Values.AccountOnlyHere.Contains(d.Id);
                devices.Add(new AccountDevice(d.Id, d.Name, "Only this PC", AccountText.Glyph(d.Platform), null, here ? "Trust on all my devices" : "Add", () => Run(() => here ? TrustEverywhereAsync(d) : InviteAsync([d]))));
            }

        if (IsOn)
            foreach (var d in _onTailscale)
                devices.Add(new AccountDevice(d.Host, d.Name, "On Tailscale", AccountText.Glyph(d.Platform), null, "Add", () => Run(() => MeetOnTailscaleAsync(d))));

        Fill(Devices, devices, d => $"{d.Id}|{d.Name}|{d.Detail}|{d.AddText}");
        var notices = new List<AccountNotice>();
        _home = "";
        if (IsOn) AddNotices(notices);
        Fill(Notices, notices, n => $"{n.Text}|{n.Button}");
    }

    private void AddNotices(List<AccountNotice> notices)
    {
        if (KeyNotice() is { } key) notices.Add(key);
        if (Recovery == "unsaved") notices.Add(new("Your recovery key was not saved.", "Make a new one", NewKey));
        // These two can cost the person their devices, so Home says them too.
        if (notices.Count > 0) _home = notices[0].Text;
        if (HasServices && !SignedIn && _settings.Values.AccountSignInEnded) notices.Add(new("This PC was signed out.", "Sign in", SignInAgain));
        foreach (var name in _differs) notices.Add(new($"{name} was set up again. Pair it with this PC again.", "", null, () => { _differs.Remove(name); Changed(); }));
        if (_trouble.Length > 0) notices.Add(new(_trouble, "", null));
        if (AccountBox.Is(_status, "keyMissing")) notices.Add(new("Open Bridgey on another of your devices to finish adding this PC.", "", null));
        if (AccountBox.Is(_status, "unconfirmed")) notices.Add(new("Check this list. No other device has confirmed it yet.", "", null));
        if (_boxGone) notices.Add(new("The copy of your devices on the account is gone.", "Make it again", () => Run(RemakeBoxAsync)));
        if (_wentBack) notices.Add(new("The account on the server went back to an older copy.", "", null, () => { _wentBack = false; Changed(); }));
        if (_conflict) notices.Add(new("Another device started a new list at the same time. This PC kept the first one.", "", null, () => { _conflict = false; Changed(); }));
    }

    /// <summary>A recovery key made on another device: who, when the old one stops, and Remove for that device.</summary>
    private AccountNotice? KeyNotice()
    {
        if (_status?["recoveryNotice"] is not JsonObject notice) return null;
        var ends = notice["endsAt"] is JsonValue v && v.TryGetValue<long>(out var at) ? at : 0;
        if (_settings.Values.AccountKeyNoticeSeen == ends) return null;
        var by = notice["by"] is JsonObject o ? Read.Text(o["deviceId"]) ?? Read.Text(o["entry"]) : Read.Text(notice["by"]);
        var maker = _members.FirstOrDefault(m => m.Id == by || m.Entry == by);
        void Close()
        {
            _settings.Values.AccountKeyNoticeSeen = ends;
            _settings.Save();
            Changed();
        }
        if (maker is null or { Self: true }) return new($"Your old recovery key stops on {AccountText.Date(ends)}.", "", null, Close);
        return new($"{maker.Name} made a new recovery key. The old one stops on {AccountText.Date(ends)}.", $"Remove {maker.Name}", () => Run(() => RemoveAsync(maker.Id, maker.Name)), Close);
    }

    /// <summary>Paired with this PC and not on the list, to offer. bridgey_core refuses the others itself: never a server, a guest, or a device by a link without its usual features.</summary>
    private IEnumerable<DeviceItem> MayAdd() =>
        _owner.Devices.Where(d => !Restricted(d) && d.Platform is "android" or "ios" or "macos" or "windows" or "linux" && _members.All(m => m.Id != d.Id));

    private static bool Restricted(DeviceItem d) => d.IsGuest || d.UsualOff || d.Platform == "cli";

    /// <summary>A paired device came, went or changed its name.</summary>
    internal void DevicesChanged()
    {
        if (!Enabled) return;
        if (IsOn) Changed();
    }

    // bridgey_core

    private JsonObject Core(JsonObject command)
    {
        try { return JsonNode.Parse(_client.Phone(PhoneArea.Account, "", command.ToJsonString())) as JsonObject ?? Failed("invalid"); }
        catch (Exception e) when (e is BridgeyException or JsonException) { return Failed("stopped"); }
    }

    private static JsonObject Failed(string error) => new() { ["ok"] = false, ["error"] = error };

    /// <summary>The answer, or an <see cref="AccountException"/> with bridgey_core's word for why not.</summary>
    private JsonObject Do(string op, params (string Key, JsonNode? Value)[] fields)
    {
        var command = new JsonObject { ["op"] = op };
        foreach (var (key, value) in fields) command[key] = value;
        var answer = Core(command);
        return AccountBox.Is(answer, "ok") ? answer : throw new AccountException(Read.Text(answer["error"]) ?? "invalid");
    }

    private JsonObject Invite(params (string Key, JsonNode? Value)[] fields)
    {
        var command = new JsonObject();
        foreach (var (key, value) in fields) command[key] = value;
        JsonObject? answer;
        try { answer = JsonNode.Parse(_client.Invite(command.ToJsonString())) as JsonObject; }
        catch (Exception e) when (e is BridgeyException or JsonException) { throw new AccountException("invalid"); }
        return AccountBox.Is(answer, "ok") ? answer! : throw new AccountException(Read.Text(answer?["error"]) ?? "invalid");
    }

    private void Refresh()
    {
        var answer = Core(new JsonObject { ["op"] = "status" });
        if (AccountBox.Is(answer, "ok"))
        {
            _status = answer["status"]?.DeepClone();
            _members = answer["trust"]?["members"] is JsonArray list ? [.. list.Select(Listed).OfType<Member>().OrderByDescending(m => m.Self).ThenBy(m => m.Name, StringComparer.CurrentCultureIgnoreCase)] : [];
        }
        Changed();
        Apps();
    }

    // App choices. Settings go over the list by themselves (bridgey_core); which apps are muted here is this PC's own data.

    /// <summary>This PC was set up again: the choices of the person's newest other PC come first.</summary>
    private bool _takesApps;

    private void Apps()
    {
        TakeApps();
        ShareApps();
    }

    private void TakeApps()
    {
        if (!_takesApps || !IsOn) return;
        var data = Core(new JsonObject { ["op"] = "data" });
        // Just joined: what the others have is still on its way.
        if (!AccountBox.Is(data, "ok") || AccountBox.Is(data, "pending")) return;
        _takesApps = false;
        var theirs = _members.Where(m => !m.Self && m.Platform == "windows").OrderByDescending(m => m.AddedAt).Select(m => data["own"]?[m.Id]?["apps"]).OfType<JsonObject>().FirstOrDefault();
        foreach (var package in theirs?.Where(a => a.Value is JsonValue v && v.TryGetValue<bool>(out var shown) && !shown).Select(a => a.Key).ToList() ?? []) _owner.Notifications.TakeMuted(package);
    }

    private void ShareApps()
    {
        if (!IsOn || _takesApps) return;
        var there = Core(new JsonObject { ["op"] = "data" })["own"]?[_client.DeviceId] as JsonObject;
        HashSet<string> known = there?["apps"] is JsonObject apps ? [.. apps.Select(a => a.Key)] : [];
        var muted = _settings.Values.MutedApps.Where(IsPackage).Order(StringComparer.Ordinal).ToList();
        // One device's own data has 4 KB on the list.
        while (muted.Sum(p => p.Length + 9) > 3_000) muted.RemoveRange(muted.Count / 2, muted.Count - muted.Count / 2);
        if (known.SetEquals(muted)) return;
        var own = there?.DeepClone() as JsonObject ?? new JsonObject();
        // What this PC keeps different is bridgey_core's part; it puts that back itself.
        own.Remove("keeps");
        own["apps"] = new JsonObject(muted.Select(p => KeyValuePair.Create(p, (JsonNode?)JsonValue.Create(false))));
        Core(new JsonObject { ["op"] = "own.put", ["data"] = own });
    }

    private static bool IsPackage(string name) => name.Length is > 0 and <= 255 && name.All(c => char.IsAsciiLetterOrDigit(c) || c is '.' or '_' or '-');

    private static Member? Listed(JsonNode? m) => Read.Text(m?["deviceId"]) is { } id
        ? new Member(id, Read.Text(m!["name"]) ?? "A device", Read.Text(m["platform"]), Read.Text(m["entry"]) ?? "", m["addedAt"] is JsonValue v && v.TryGetValue<long>(out var at) ? at : 0, AccountBox.Is(m, "self"))
        : null;

    /// <summary>
    /// The person's own lock, right before each op that needs it. True only for a real yes; the caller then says
    /// "unlocked" in the very next command.
    /// </summary>
    private async Task<bool> UnlockAsync(string reason)
    {
        if (_host is null) return false;
        switch (await _host.UnlockAsync(reason))
        {
            case UnlockAnswer.Unlocked: return true;
            case UnlockAnswer.NoLock:
                Problem("Set up a PIN or password in Windows first.", "Open Windows Settings", () =>
                {
                    _host.OpenLockSettings();
                    Show(null);
                    return Task.CompletedTask;
                });
                return false;
            default: return false;
        }
    }

    // Running a step

    /// <summary>One step at a time. A refusal goes under the field that caused it, or becomes its own sentence with Try again.</summary>
    private async void Run(Func<Task> step, AccountCard? on = null)
    {
        if (_working) return;
        _working = true;
        if (on is not null) on.Working = true;
        Raise(nameof(Ready));
        try { await step(); }
        catch (OperationCanceledException) { }
        catch (AccountException e)
        {
            var text = AccountText.Of(e.Code);
            if (on is { HasField: true } && ReferenceEquals(on, _card)) on.Error = text;
            else if (on is null && ShowsTurnOn) Error = text;
            else if (e.Code == "signed_out") Problem(text, "Sign in", () =>
            {
                SignInAgain();
                return Task.CompletedTask;
            });
            else Problem(text, "Try again", async () =>
            {
                Show(on is { Busy: false } ? on : null);
                await step();
            });
        }
        finally
        {
            _working = false;
            if (on is not null) on.Working = false;
            Raise(nameof(Ready));
        }
    }

    /// <summary>One sentence and one button, with Cancel to leave it.</summary>
    private void Problem(string text, string button, Func<Task> action) =>
        Show(new AccountCard { Title = text, Primary = button, OnPrimary = _ => action(), Secondary = "Cancel", OnSecondary = _ => Close() });

    private Task Close()
    {
        StopJoining();
        Show(null);
        return Task.CompletedTask;
    }

    public void Primary() => Press(c => c.OnPrimary);
    public void Secondary() => Press(c => c.OnSecondary);
    public void Link() => Press(c => c.OnLink);

    private void Press(Func<AccountCard, Func<AccountCard, Task>?> which)
    {
        var card = Card;
        if (which(card) is { } step) Run(() => step(card), card);
    }

    // Turning it on and signing in

    private async Task LoadOptionsAsync()
    {
        try { _options = await _service!.OptionsAsync(); }
        catch (AccountException) { return; }
        Changed();
    }

    /// <summary>From the welcome screen: this PC joins the person's devices, and never makes a new account.</summary>
    public void Restore()
    {
        _restoring = State != "on";
        Show(null);
    }

    public void Back()
    {
        _signingIn = false;
        _restoring = false;
        _password = "";
        Error = "";
        Show(null);
    }

    public void SignInAgain()
    {
        _signingIn = true;
        _email = _service?.Email is { Length: > 0 } email ? email : _email;
        Show(null);
    }

    public void ContinueSignedIn() => Run(SignedInAsync);

    public void UseAnother() => Run(async () =>
    {
        await _service!.SignOutAsync();
        SignInAgain();
    });

    public void WhatWeStore() => Show(new AccountCard
    {
        Title = "What we store",
        Lines = HasServices
            ? ["Your email address, and when and from which IP address you signed in.", "One locked copy of your list of devices and settings. We cannot open it.", "With Tailscale alone, nothing."]
            : ["With Tailscale, nothing. Your devices keep the list themselves."],
        Primary = "Done",
        OnPrimary = _ => Close(),
    });

    public void Create() => Run(async () =>
    {
        CheckForm();
        if (_password.Length < _options.MinPassword)
        {
            Error = $"Use at least {_options.MinPassword} characters.";
            return;
        }
        await _service!.SignUpAsync(_email.Trim());
        Show(CodeCard());
    });

    private AccountCard CodeCard() => new()
    {
        Title = $"Enter the code we sent to {_email.Trim()}",
        Field = "Six-digit code",
        Primary = "Continue",
        OnPrimary = async card =>
        {
            var code = new string([.. card.Value.Where(char.IsAsciiDigit)]);
            if (code.Length != 6) throw new AccountException("INVALID_CODE");
            await _service!.EmailCodeAsync(_email.Trim(), code, _password);
            await SignedInAsync();
        },
        Secondary = "Cancel",
        OnSecondary = _ => Close(),
        Link = "Send it again",
        OnLink = _ => _service!.SignUpAsync(_email.Trim()),
    };

    public void SignIn() => Run(async () =>
    {
        CheckForm();
        await _service!.PasswordAsync(_email.Trim(), _password);
        await SignedInAsync();
    });

    private void CheckForm()
    {
        if (_email.Trim().IndexOf('@') < 1) throw new AccountException("invalid_grant");
        if (_password.Length == 0) throw new AccountException("invalid_grant");
    }

    public void ForgotPassword() => Run(async () =>
    {
        if (_email.Trim().IndexOf('@') < 1)
        {
            Error = "Type your email first.";
            return;
        }
        await _service!.ResetPasswordAsync(_email.Trim());
        Show(new AccountCard { Title = $"If {_email.Trim()} has an account, a link to choose a new password is on its way", Primary = "Done", OnPrimary = _ => Close() });
    });

    public void Google() => Run(async () =>
    {
        using var cancel = new CancellationTokenSource(TimeSpan.FromMinutes(10));
        var card = new AccountCard { Title = "Finish signing in in your browser", Busy = true, Secondary = "Cancel" };
        // Cancel has to work while this step runs, so it does not go through Run.
        _cancelBrowser = cancel;
        Show(card);
        try { await _service!.BrowserAsync(_host!.OpenBrowser, cancel.Token); }
        catch (OperationCanceledException)
        {
            Show(null);
            return;
        }
        finally { _cancelBrowser = null; }
        _host!.Show();
        await SignedInAsync();
    });

    private CancellationTokenSource? _cancelBrowser;

    /// <summary>Cancel on a step that is still running.</summary>
    public void CancelRunning()
    {
        if (_cancelBrowser is { } browser) browser.Cancel();
        else Secondary();
    }

    private async Task SignedInAsync()
    {
        _password = "";
        _signingIn = false;
        _box!.Reset();
        SignInEnded(false);
        try { await FindDevicesAsync(); }
        catch (AccountException e) when (e.Code != "signed_out") { Problem(AccountText.Of(e.Code), "Try again", SignedInAsync); }
    }

    private async Task FindDevicesAsync()
    {
        if (IsOn)
        {
            // Listed already: signing in again, or an account for a list that had only Tailscale.
            if (Recovery == "none")
            {
                var (there, _) = await _service!.BoxAsync(null);
                if (there is null) await StepUpAsync();
                else OtherList();
                return;
            }
            Show(null);
            _ = SyncAsync(true);
            return;
        }
        Show(new AccountCard { Title = "Looking for your devices", Busy = true });
        var (box, _) = await _service!.BoxAsync(null);
        if (box is not null) await AskAsync();
        else if (_restoring)
            Show(new AccountCard { Title = "This account has no devices yet", Primary = "Start with this PC", OnPrimary = _ => StartAsync("account"), Secondary = "Cancel", OnSecondary = _ => Close() });
        else await StartAsync("account");
    }

    private void OtherList() => Problem(AccountText.Of("other_list"), "Sign out", async () =>
    {
        await _service!.SignOutAsync();
        Show(null);
    });

    /// <summary>The first device.</summary>
    private Task StartAsync(string via)
    {
        var answer = Do("start", ("via", via));
        _restoring = false;
        Refresh();
        if (Read.Text(answer["recoveryKey"]) is { } key) ShowKey(key, offer: true);
        else Offer();
        return Task.CompletedTask;
    }

    public void ContinueWithTailscale() => Run(async () =>
    {
        if (!await TailscaleReadyAsync(ContinueWithTailscale)) return;
        // Two first devices would make two lists, so this has to be asked.
        if (_restoring) WaitOnTailscale();
        else Show(new AccountCard
        {
            Title = "Have you done this on another device?",
            Primary = "Yes, add this PC",
            OnPrimary = _ =>
            {
                WaitOnTailscale();
                return Task.CompletedTask;
            },
            Secondary = "No, start here",
            OnSecondary = _ => StartAsync("tailscale"),
            Link = "Cancel",
            OnLink = _ => Close(),
        });
    });

    private async Task<bool> TailscaleReadyAsync(Action again)
    {
        var state = _host is null ? TailscaleState.Missing : await _host.TailscaleAsync();
        if (state == TailscaleState.Ready) return true;
        var (title, button) = AccountText.Of(state);
        Show(new AccountCard
        {
            Title = title,
            Primary = button,
            OnPrimary = _ =>
            {
                if (state == TailscaleState.Missing) _host?.OpenBrowser("https://tailscale.com/download/windows");
                else if (state is TailscaleState.Stopped or TailscaleState.SignedOut) _host?.OpenTailscale();
                else _owner.Post(again);
                Show(null);
                return Task.CompletedTask;
            },
            Secondary = "Cancel",
            OnSecondary = _ => Close(),
        });
        return false;
    }

    // The recovery key

    /// <summary>Shown once. The key lives only in this card, and is gone when the card is.</summary>
    private void ShowKey(string key, bool offer) => Show(new AccountCard
    {
        Title = "Save your recovery key",
        Text = "We cannot recover it for you.",
        Key = [.. key.Split('-')],
        Field = "Last four characters",
        Primary = "Done",
        OnPrimary = card =>
        {
            if (AccountText.LastFour(card.Value) != AccountText.LastFour(key))
            {
                card.Error = "These are not the last four characters.";
                return Task.CompletedTask;
            }
            Do("recovery.saved");
            Show(null);
            Refresh();
            if (offer) Offer();
            // Not waited for: the next step must not hang on the network.
            _ = SyncAsync(true);
            return Task.CompletedTask;
        },
    });

    public void CopyKey() => _host?.CopySecret(string.Join('-', Card.Key));

    public void SaveKey()
    {
        var card = Card;
        if (_host is null || !card.HasKey) return;
        Run(async () =>
        {
            if (await _host.SaveAsync("Bridgey recovery key", ".pdf") is not { } path) return;
            try { await File.WriteAllBytesAsync(path, RecoveryPdf.Make(string.Join('-', card.Key))); }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException) { card.Error = "Bridgey couldn't save the file there."; }
        }, card);
    }

    public void NewKey() => Show(new AccountCard
    {
        Title = "New recovery key",
        Text = "Without the old key, it still works for 7 days.",
        Field = "Old recovery key, if you have it",
        Primary = "Continue",
        OnPrimary = async card =>
        {
            var old = card.Value.Trim();
            if (old.Length > 0) Do("recovery.check", ("recoveryKey", old));
            if (!await UnlockAsync("Make a new recovery key")) return;
            var answer = old.Length > 0 ? Do("recovery.new", ("oldKey", old), ("unlocked", true)) : Do("recovery.new", ("unlocked", true));
            ShowKey(Read.Text(answer["recoveryKey"]) ?? throw new AccountException("invalid"), offer: false);
        },
        Secondary = "Cancel",
        OnSecondary = _ => Close(),
    });

    /// <summary>From Tailscale alone to an account: the same list, now with a recovery key and a box.</summary>
    private async Task StepUpAsync()
    {
        if (!await UnlockAsync("Add your account"))
        {
            if (_card is null or { Busy: true }) Show(null);
            return;
        }
        ShowKey(Read.Text(Do("recovery.new", ("unlocked", true))["recoveryKey"]) ?? throw new AccountException("invalid"), offer: false);
    }

    // This PC joins

    /// <summary>Asks a device the person has. Nothing is pushed: it looks when Bridgey opens there.</summary>
    private async Task AskAsync()
    {
        StopJoining();
        Do("join.start", ("via", "account"));
        var joining = _joining = new Joining("account");
        JsonObject made;
        // Without a name: the service can read what the request carries.
        try { made = Invite(("op", "make"), ("name", "")); }
        catch (AccountException e) when (e.Code == "connect_off")
        {
            StopJoining();
            Problem("Connect away from home is off.", "Turn on", async () =>
            {
                _settings.ConnectAway = true;
                await AskAsync();
            });
            return;
        }
        joining.Invite = joining.Pairing = made["id"]?.GetValue<ulong>();
        var expires = made["expiresAt"]?.GetValue<long>() ?? 0;
        try
        {
            var offer = Do("request.make", ("link", Read.Text(made["link"])));
            joining.Approval = (await _service!.AskAsync(Read.Text(offer["offer"]) ?? "", joining.Cancel.Token)).Id;
        }
        catch (AccountException e)
        {
            // The recovery key works without anyone's answer, and so does pairing on the same network.
            Waiting(joining, AccountText.Of(e.Code), busy: false);
            return;
        }
        Waiting(joining, "", busy: true);
        _ = PollAsync(joining, DateTimeOffset.FromUnixTimeMilliseconds(expires));
    }

    private void WaitOnTailscale()
    {
        StopJoining();
        Do("join.start", ("via", "tailscale"));
        var joining = _joining = new Joining("tailscale");
        Waiting(joining, "", busy: true);
        // The person's other devices there, to choose from.
        Core(new JsonObject { ["op"] = "tailscale" });
        _ = ExpireAsync(joining, TailscaleWithin);
    }

    private void Waiting(Joining joining, string text, bool busy)
    {
        AllowPairing();
        var card = new AccountCard
        {
            Title = "Open Bridgey on one of your devices",
            Text = text,
            Busy = busy,
            Secondary = "Cancel",
            OnSecondary = _ => Close(),
            Link = joining.Via == "account" ? "Use my recovery key" : "",
            OnLink = _ => UseKey(),
        };
        card.Nearby = NearbyPicks();
        Show(card);
    }

    private List<AccountPick> NearbyPicks()
    {
        var picks = _joining?.Via == "tailscale" ? _onTailscale.Select(d => new AccountPick(d.Name, AccountText.Glyph(d.Platform), () => PairWith(null, d.Host, d.Port))).ToList() : [];
        // One device can be on both; the network's own name for it is the same.
        picks.AddRange(_owner.Nearby.Where(n => picks.All(p => p.Name != n.Name)).Select(n => new AccountPick(n.Name, n.Glyph, () => PairWith(n.DeviceId, n.Host, n.Port))));
        return picks;
    }

    internal void NearbyChanged()
    {
        if (!Enabled) return;
        if (_joining is { With: null } && _card is { HasCode: false } card) card.Nearby = NearbyPicks();
    }

    /// <summary>A device of one's own on the same network, instead of waiting for it to look.</summary>
    private void PairWith(string? deviceId, string host, ushort port)
    {
        if (_joining is not { } joining) return;
        try { joining.Pairing = _client.Pair(deviceId, host, port); }
        catch (BridgeyException e) { Problem(e.Message, "Try again", () => Again(joining)); }
    }

    private Task Again(Joining before)
    {
        StopJoining();
        if (before.Via == "account") return AskAsync();
        WaitOnTailscale();
        return Task.CompletedTask;
    }

    private async Task PollAsync(Joining joining, DateTimeOffset expires)
    {
        try
        {
            while (DateTimeOffset.UtcNow < expires)
            {
                await Task.Delay(PollEvery, joining.Cancel.Token);
                // A code is on the screen: the two devices have found each other.
                if (joining.With is not null) return;
                Approval? now;
                try { now = await _service!.ApprovalAsync(joining.Approval!, joining.Cancel.Token); }
                catch (AccountException e) when (e.Code is "offline" or "unavailable" or "slow_down") { continue; }
                if (now is null) break;
                if (now.State == "declined")
                {
                    StopJoining();
                    Problem("Your other device said no.", "Use my recovery key", UseKey);
                    return;
                }
                if (now.State == "answered") return;
            }
        }
        catch (OperationCanceledException) { return; }
        catch (AccountException e)
        {
            StopJoining();
            Problem(AccountText.Of(e.Code), "Ask again", () => Again(joining));
            return;
        }
        if (joining.With is null) NobodyAnswered(joining);
    }

    private async Task ExpireAsync(Joining joining, TimeSpan after)
    {
        try { await Task.Delay(after, joining.Cancel.Token); }
        catch (OperationCanceledException) { return; }
        if (ReferenceEquals(joining, _joining) && _card is { HasCode: false }) NobodyAnswered(joining);
    }

    private void NobodyAnswered(Joining joining)
    {
        if (!ReferenceEquals(joining, _joining)) return;
        StopJoining();
        Problem("No device answered.", "Ask again", () => Again(joining));
    }

    /// <summary>Everything this PC started to get onto a list: the request, the invite, the pairing.</summary>
    private void StopJoining()
    {
        if (_joining is not { } joining) return;
        _joining = null;
        joining.Cancel.Cancel();
        foreach (var pairing in new[] { joining.Pairing, joining.Invite }.OfType<ulong>().Distinct())
        {
            try { _client.CancelPairing(pairing); }
            catch (BridgeyException) { }
        }
        Core(new JsonObject { ["op"] = "join.cancel" });
        try { _client.AllowPairing(TimeSpan.Zero); }
        catch (BridgeyException) { }
        if (joining.Approval is { } id) _ = Quietly(() => _service!.WithdrawAsync(id));
    }

    private static async Task Quietly(Func<Task> work)
    {
        try { await work(); }
        catch (Exception e) when (e is AccountException or OperationCanceledException) { }
    }

    private void AllowPairing()
    {
        try { _client.AllowPairing(TimeSpan.FromMinutes(2)); }
        catch (BridgeyException) { }
    }

    // The recovery key instead of a device

    private Task UseKey()
    {
        StopJoining();
        Show(new AccountCard
        {
            Title = "Use your recovery key",
            Field = "Recovery key",
            Primary = "Continue",
            OnPrimary = card => PreviewAsync(card.Value.Trim()),
            Secondary = "Cancel",
            OnSecondary = _ => Close(),
        });
        return Task.CompletedTask;
    }

    /// <summary>Shows what the key opens before anything changes.</summary>
    private async Task PreviewAsync(string key)
    {
        Do("recovery.check", ("recoveryKey", key));
        var (box, _) = await _service!.BoxAsync(null);
        if (box is null) throw new AccountException("no_box");
        LockedBox use = box;
        JsonObject found;
        var clean = false;
        try { found = Do("restore", ("recoveryKey", key), ("box", use.Box), ("revision", use.Revision)); }
        catch (AccountException e) when (e.Code is "wrong_key" or "cannot_open")
        {
            // Someone with a listed device may have replaced the key: an older copy still opens, and then only a new
            // list with this PC alone is safe.
            if (await OlderAsync(key) is not { } older) throw;
            (use, found, clean) = (older.Box, older.Found, true);
        }
        var names = found["devices"] is JsonArray list ? list.Select(d => Read.Text((d as JsonObject)?["name"]) ?? Read.Text(d)).OfType<string>().ToList() : [];
        var changed = found["lastChange"] is JsonValue v && v.TryGetValue<long>(out var at) ? AccountText.Date(at) : "";
        Show(new AccountCard
        {
            Title = clean ? "Your key opens an older copy only" : "Restore these devices?",
            Text = clean ? "This PC starts a new list, and every other device has to join again." : changed.Length > 0 ? $"Last changed {changed}" : "",
            Lines = names,
            Primary = clean ? "Start a new list" : "Restore",
            OnPrimary = async _ =>
            {
                // The copy there now was locked with another key and only goes when the person says so, before anything changes.
                if (clean && (_host is null || !await _host.ConfirmAsync("Replace the copy on the account?", "It was made with another recovery key.", "Replace"))) return;
                await AcceptAsync(key, use, clean, replace: clean);
            },
            Secondary = "Cancel",
            OnSecondary = _ => Close(),
            Link = clean ? "" : "Start a new list instead",
            OnLink = async _ =>
            {
                if (_host is not null && await _host.ConfirmAsync("Start a new list?", "Every other device has to join again.", "Start")) await AcceptAsync(key, use, clean: true, replace: false);
            },
        });
    }

    private async Task<(LockedBox Box, JsonObject Found)?> OlderAsync(string key)
    {
        foreach (var revision in await _service!.VersionsAsync())
        {
            if (await _service.VersionAsync(revision) is not { } box) continue;
            var found = Core(new JsonObject { ["op"] = "restore", ["recoveryKey"] = key, ["box"] = box.Box, ["revision"] = box.Revision, ["clean"] = true });
            if (AccountBox.Is(found, "ok")) return (box, found);
        }
        return null;
    }

    /// <param name="replace">The copy at the service was locked with another key, and the person said that it may go.</param>
    private async Task AcceptAsync(string key, LockedBox box, bool clean, bool replace)
    {
        if (!await UnlockAsync("Restore your devices")) return;
        var command = new JsonObject { ["op"] = "restore", ["recoveryKey"] = key, ["box"] = box.Box, ["accept"] = true, ["unlocked"] = true };
        if (clean) command["clean"] = true;
        // Without a revision it makes the first box, in place of the one that goes.
        if (!replace) command["revision"] = box.Revision;
        var answer = Core(command);
        if (!AccountBox.Is(answer, "ok")) throw new AccountException(Read.Text(answer["error"]) ?? "invalid");
        if (answer["write"] is not JsonObject write) throw new AccountException("invalid");
        // bridgey_core holds the restored list aside until the service has its box.
        var written = false;
        try
        {
            if (replace) await _service!.DeleteBoxAsync();
            switch (await _box!.PutAsync(write))
            {
                case BoxWrite.Changed:
                    // Start over from what is there now.
                    await PreviewAsync(key);
                    return;
                case BoxWrite.NotAWriter:
                    throw new AccountException("cannot_open");
            }
            written = true;
        }
        finally
        {
            if (!written) Core(new JsonObject { ["op"] = "restore.cancel" });
        }
        _restoring = false;
        _takesApps = true;
        Refresh();
        if (Read.Text(answer["recoveryKey"]) is { } made) ShowKey(made, offer: true);
        else Show(null);
    }

    // A device to add here

    /// <summary>Looks for a request at the service. bridgey_core says when: at start, on reconnecting, every five minutes.</summary>
    private async Task LookAsync()
    {
        if (!SignedIn || !IsOn || _adding is not null) return;
        IReadOnlyList<Approval> waiting;
        try { waiting = await _service!.ApprovalsAsync(); }
        catch (AccountException) { return; }
        foreach (var gone in _requests.Where(id => waiting.All(a => a.Id != id || a.State != "waiting")).ToList())
        {
            _requests.Remove(gone);
            Unqueue(gone);
        }
        foreach (var approval in waiting.Where(a => a.State == "waiting" && _asks.All(q => q.Id != a.Id)))
        {
            var read = Core(new JsonObject { ["op"] = "request.read", ["offer"] = approval.Offer });
            if (!AccountBox.Is(read, "ok") || Read.Text(read["link"]) is not { } link) continue;
            var title = $"Add {AccountText.Kind(Read.Text(read["platform"]))} to your devices?";
            _requests.Add(approval.Id);
            Queue(approval.Id, new AccountCard
            {
                Title = title,
                Primary = "Continue",
                OnPrimary = _ => MeetAsync(approval.Id, link),
                Secondary = "Not me",
                OnSecondary = _ => DeclineAsync(approval.Id),
            });
            _host?.Notify(title, approval.Id);
        }
    }

    private void Queue(string id, AccountCard card)
    {
        _asks.RemoveAll(q => q.Id == id);
        _asks.Add((id, card));
        Changed();
    }

    private void Unqueue(string id)
    {
        if (_asks.RemoveAll(q => q.Id == id) == 0) return;
        _host?.RemoveNotice();
        Changed();
    }

    /// <summary>Continue or Not me on the notification.</summary>
    public void AnswerFromNotice(string request, bool yes)
    {
        if (!Enabled) return;
        if (_asks.All(q => q.Id != request)) return;
        if (yes) _host?.Show();
        var card = _asks.First(q => q.Id == request).Card;
        if ((yes ? card.OnPrimary : card.OnSecondary) is { } step) Run(() => step(card), card);
    }

    private async Task DeclineAsync(string id)
    {
        Unqueue(id);
        await _service!.DeclineAsync(id);
    }

    /// <summary>The person said yes to a request: the two devices meet over its invite, and show the code.</summary>
    private async Task MeetAsync(string id, string link)
    {
        JsonObject met;
        try { met = Invite(("op", "accept"), ("link", link)); }
        catch (AccountException e) when (e.Code == "connect_off")
        {
            Problem("Connect away from home is off.", "Turn on", async () =>
            {
                _settings.ConnectAway = true;
                await MeetAsync(id, link);
            });
            return;
        }
        catch (AccountException e)
        {
            Unqueue(id);
            throw new AccountException(e.Code == "expired" ? "expired" : "invalid");
        }
        var pairing = met["id"]?.GetValue<ulong>() ?? 0;
        _adding = new Adding { Pairing = pairing };
        Unqueue(id);
        Show(new AccountCard { Title = "Connecting", Busy = true, Secondary = "Cancel", OnSecondary = _ => StopAdding() });
        try { await _service!.AnswerAsync(id); }
        catch (AccountException e) when (e.Code is "not_found" or "already_answered")
        {
            await StopAdding();
            throw new AccountException("expired");
        }
    }

    private Task StopAdding()
    {
        if (_adding is { } adding)
        {
            _adding = null;
            try { _client.CancelPairing(adding.Pairing); }
            catch (BridgeyException) { }
        }
        Show(null);
        return Task.CompletedTask;
    }

    /// <summary>
    /// Pairing events of a device that joins, here or there. True when they are ours, so the pairing page leaves them alone.
    /// </summary>
    internal bool HandlePairing(BridgeyEvent e)
    {
        if (!Enabled) return false;
        switch (e.Kind)
        {
            case BridgeyEventKind.PairingWaiting:
                return _joining?.Pairing == e.Id || _adding?.Pairing == e.Id;
            case BridgeyEventKind.PairingCode when _joining is { } joining:
                joining.Pairing = e.Id;
                joining.With = e.DeviceId ?? "";
                ShowTheirCode(joining, e.Name ?? "your other device", PairingViewModel.FormatCode(e.Text ?? ""));
                return true;
            case BridgeyEventKind.PairingCode when _adding?.Pairing == e.Id || FoundByCore(e):
                _adding ??= new Adding { Pairing = e.Id };
                _adding.DeviceId = e.DeviceId ?? "";
                _adding.Name = e.Name ?? "A device";
                ShowMyCode(_adding, PairingViewModel.FormatCode(e.Text ?? ""));
                return true;
            case BridgeyEventKind.PairingFinished when _joining is { } joining && (joining.Pairing == e.Id || joining.Invite == e.Id):
                if (e.Status == 0) Paired(joining, e.DeviceId);
                else
                {
                    StopJoining();
                    if (e.Text != "cancelled") Problem(e.Text is "invite_expired" or "invite_unreached" ? "No device answered." : PairingViewModel.Reason(e.Text ?? "", e.Name ?? "the other device"), "Ask again", () => Again(joining));
                    else Show(null);
                }
                return true;
            case BridgeyEventKind.PairingFinished when _adding is { } adding && adding.Pairing == e.Id:
                if (e.Status == 0)
                {
                    adding.DeviceId = e.DeviceId ?? adding.DeviceId;
                    adding.Name = e.Name ?? adding.Name;
                    // In the middle of something else: the question waits its turn.
                    if (_working)
                    {
                        _adding = null;
                        Question(adding);
                    }
                    else Run(() => ApproveAsync(adding));
                }
                else
                {
                    _adding = null;
                    Unqueue("code");
                    if (_card is { Busy: false, HasCode: false }) return true;
                    if (e.Text == "cancelled") Show(null);
                    else Show(new AccountCard { Title = PairingViewModel.Reason(e.Text ?? "", adding.Name.Length > 0 ? adding.Name : "The other device"), Primary = "Done", OnPrimary = _ => Close() });
                }
                return true;
            default:
                return false;
        }
    }

    /// <summary>
    /// A code nobody here asked for: on the Tailscale way bridgey_core looks for new devices by itself. A pairing from
    /// outside needs Allow pairing on this PC, so with that off it can be nothing else.
    /// </summary>
    private bool FoundByCore(BridgeyEvent e)
    {
        if (!IsOn || _adding is not null || _owner.Pairing.IsActive) return false;
        try { return _client.Snapshot().AllowPairingSeconds == 0; }
        catch (BridgeyException) { return false; }
    }

    private void ShowTheirCode(Joining joining, string name, string code) => Show(new AccountCard
    {
        Title = $"Does {name} show this code?",
        Code = code,
        Primary = "Codes match",
        OnPrimary = _ =>
        {
            Confirm(joining.Pairing, true);
            Show(new AccountCard { Title = $"Waiting for {name}", Busy = true, Secondary = "Cancel", OnSecondary = _ => Close() });
            return Task.CompletedTask;
        },
        Secondary = "Cancel",
        OnSecondary = _ =>
        {
            Confirm(joining.Pairing, false);
            return Close();
        },
        Link = joining.Via == "account" ? "Use my recovery key" : "",
        OnLink = _ =>
        {
            Confirm(joining.Pairing, false);
            return UseKey();
        },
    });

    private void ShowMyCode(Adding adding, string code)
    {
        var card = new AccountCard
        {
            Title = $"Add {adding.Name} to your devices?",
            Code = code,
            AsksScope = true,
            Primary = "Codes match",
            OnPrimary = answered =>
            {
                adding.Scope = answered.Scope == 1 ? "device" : "all";
                Unqueue("code");
                Confirm(adding.Pairing, true);
                Show(new AccountCard { Title = $"Waiting for {adding.Name}", Busy = true, Secondary = "Cancel", OnSecondary = _ => StopAdding() });
                return Task.CompletedTask;
            },
            Secondary = "Not me",
            OnSecondary = _ =>
            {
                Unqueue("code");
                Confirm(adding.Pairing, false);
                _adding = null;
                Show(null);
                return Task.CompletedTask;
            },
        };
        // Never in place of a step the person is on: a recovery key is shown only once.
        if (_card is null or { Busy: true }) Show(card);
        else Queue("code", card);
        _host?.Notify($"Add {adding.Name} to your devices?");
    }

    private void Confirm(ulong? pairing, bool yes)
    {
        if (pairing is not { } id) return;
        try { _client.ConfirmPairing(id, yes); }
        catch (BridgeyException) { }
    }

    /// <summary>Paired: from here bridgey_core listens to that device only, and its person chooses.</summary>
    private void Paired(Joining joining, string? deviceId)
    {
        joining.With = deviceId ?? joining.With ?? "";
        joining.Pairing = null;
        joining.Invite = null;
        joining.Approval = null;
        _ = ExpireAsync(joining, AnswerWithin);
    }

    /// <summary>
    /// The yes, after the lock. bridgey_core knows the device's key, name and kind, gives it the usual features with the
    /// screens off, and refuses a server, a guest or a device it knows only by a link.
    /// </summary>
    private async Task ApproveAsync(Adding adding)
    {
        if (!await UnlockAsync($"Add {adding.Name} to your devices"))
        {
            // Paired, and nothing signed: the question stays until it is answered.
            _adding = null;
            Question(adding);
            if (_card is { Busy: true }) Show(null);
            return;
        }
        JsonObject answer;
        try { answer = Do("approve", ("deviceId", adding.DeviceId), ("scope", adding.Scope), ("unlocked", true)); }
        finally { _adding = null; }
        Unqueue(adding.DeviceId);
        if (!AccountBox.Is(answer, "queued"))
        {
            Approved(adding, AccountBox.Is(answer, "waiting"));
            return;
        }
        _queued = adding;
        Show(new AccountCard
        {
            Title = $"Waiting for {adding.Name}",
            Busy = true,
            Secondary = "Cancel",
            OnSecondary = _ =>
            {
                _queued = null;
                Core(new JsonObject { ["op"] = "decline", ["deviceId"] = adding.DeviceId });
                Show(null);
                return Task.CompletedTask;
            },
        });
        _ = GiveUpAsync(adding);
    }

    private async Task GiveUpAsync(Adding adding)
    {
        await Task.Delay(AskWithin);
        if (!ReferenceEquals(_queued, adding)) return;
        _queued = null;
        Tell($"{adding.Name} did not ask to join your devices");
    }

    /// <summary>News that needs no answer. It never takes the place of something the person is filling in, or of a recovery key.</summary>
    private void Tell(string title, string text = "")
    {
        if (_card is { HasField: true }) return;
        Show(new AccountCard { Title = title, Text = text, Primary = "Done", OnPrimary = _ => Close() });
    }

    private static string HasToConfirm(string name) => $"One of your computers has to confirm {name}";

    private void Approved(Adding adding, bool waits)
    {
        _settings.Values.AccountOnlyHere.Remove(adding.DeviceId);
        if (adding.Scope == "device") _settings.Values.AccountOnlyHere.Add(adding.DeviceId);
        _settings.Save();
        Refresh();
        if (waits) Tell(HasToConfirm(adding.Name));
        else Tell($"{adding.Name} is added", "Showing and controlling screens stays off until you turn it on.");
    }

    /// <summary>A device of the person's that Tailscale shows and this PC has not paired with, such as a phone, which cannot look itself.</summary>
    private Task MeetOnTailscaleAsync(Place device)
    {
        try { _adding = new Adding { Pairing = _client.Pair(null, device.Host, device.Port), Name = device.Name }; }
        catch (BridgeyException) { throw new AccountException("not_connected"); }
        Show(new AccountCard { Title = $"Open Bridgey on {device.Name}", Busy = true, Secondary = "Cancel", OnSecondary = _ => StopAdding() });
        return Task.CompletedTask;
    }

    /// <summary>A paired device wants to join, and no code is on the screen any more.</summary>
    private void Question(Adding adding) => Queue(adding.DeviceId, new AccountCard
    {
        Title = $"Add {adding.Name} to your devices?",
        AsksScope = true,
        Primary = "Add",
        OnPrimary = card =>
        {
            adding.Scope = card.Scope == 1 ? "device" : "all";
            return ApproveAsync(adding);
        },
        Secondary = "Not me",
        OnSecondary = _ =>
        {
            Unqueue(adding.DeviceId);
            // Paired it stays, as a device of this PC only.
            Core(new JsonObject { ["op"] = "decline", ["deviceId"] = adding.DeviceId });
            return Task.CompletedTask;
        },
    });

    // Devices that are paired already

    private void Offer()
    {
        var picks = MayAdd().Where(d => d.IsConnected).Select(d => new AccountPick(d.Name, AccountText.Glyph(d.Platform), null, d.Id)).ToList();
        if (picks.Count == 0)
        {
            Show(null);
            return;
        }
        Show(new AccountCard
        {
            Title = "Add your other devices?",
            Choices = picks,
            Primary = "Add",
            OnPrimary = _ => InviteAsync([.. picks.Where(p => p.Chosen).Select(p => _owner.Devices.FirstOrDefault(d => d.Id == p.DeviceId)).OfType<DeviceItem>()]),
            Secondary = "Not now",
            OnSecondary = _ => Close(),
        });
    }

    /// <summary>Asks devices that compared a code with this PC before. Nothing is signed until each has said yes.</summary>
    private async Task InviteAsync(IReadOnlyList<DeviceItem> devices)
    {
        if (devices.Count == 0)
        {
            Show(null);
            return;
        }
        if (devices.Any(d => !d.IsConnected)) throw new AccountException("not_connected");
        if (!await UnlockAsync(devices.Count == 1 ? $"Add {devices[0].Name} to your devices" : "Add your devices")) return;
        foreach (var d in devices)
            Do("invite.paired", ("deviceId", d.Id), ("unlocked", true));
        Show(new AccountCard { Title = devices.Count == 1 ? $"Say yes on {devices[0].Name}" : "Say yes on each device", Primary = "Done", OnPrimary = _ => Close() });
    }

    private void Invited(string from, string name) => Queue("invited " + from, new AccountCard
    {
        Title = $"{name} asks to add this PC to your devices",
        Primary = "Add",
        OnPrimary = _ => AnswerInvite(from, true),
        Secondary = "Not me",
        OnSecondary = _ => AnswerInvite(from, false),
    });

    private Task AnswerInvite(string from, bool yes)
    {
        Unqueue("invited " + from);
        Do("invite.answer", ("deviceId", from), ("yes", yes));
        return Task.CompletedTask;
    }

    private async Task TrustEverywhereAsync(DeviceItem device)
    {
        if (!device.IsConnected) throw new AccountException("not_connected");
        if (!await UnlockAsync($"Trust {device.Name} on all your devices")) return;
        Do("approve", ("deviceId", device.Id), ("scope", "all"), ("unlocked", true));
        _settings.Values.AccountOnlyHere.Remove(device.Id);
        _settings.Save();
        Refresh();
    }

    // Managing

    private async Task RemoveAsync(string id, string name)
    {
        if (_host is null || !await _host.ConfirmAsync($"Remove {name}?", "A device that is offline trusts it until it next connects.", "Remove")) return;
        if (!await UnlockAsync($"Remove {name}")) return;
        Do("remove", ("deviceId", id), ("unlocked", true));
        _owner.AccountRemoved(id);
        Refresh();
    }

    public void SaveCopy() => Run(async () =>
    {
        var copy = Do("export")["copy"];
        var file = new JsonObject { ["devices"] = Read.Text(copy) is { } text ? JsonNode.Parse(text) : copy?.DeepClone() };
        if (SignedIn) file["account"] = await _service!.ExportAsync();
        if (_host is null || await _host.SaveAsync("Bridgey account", ".json") is not { } path) return;
        try
        {
            await using var stream = File.Create(path);
            await using var writer = new Utf8JsonWriter(stream, new JsonWriterOptions { Indented = true });
            file.WriteTo(writer);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException) { Problem("Bridgey couldn't save the file there.", "Done", Close); }
    });

    /// <summary>Ends the sign-in only: this PC stays on the list and keeps its devices.</summary>
    public void SignOut() => Run(async () =>
    {
        await _service!.SignOutAsync();
        _box!.Reset();
        SignInEnded(false);
        Show(null);
    });

    /// <summary>Takes this PC off the list, on purpose.</summary>
    public void Leave() => Run(async () =>
    {
        var alone = IsOn && _members.All(m => m.Self);
        var text = !alone ? "This PC leaves your list of devices." : ByAccount ? "Only your recovery key brings this list back." : "This list is gone for good.";
        if (_host is null || !await _host.ConfirmAsync("Leave your devices?", text, "Leave")) return;
        Do("leave");
        _settings.Values.AccountOnlyHere.Clear();
        _settings.Save();
        (_boxGone, _wentBack, _conflict, _writeDue, _trouble) = (false, false, false, false, "");
        _box?.Reset();
        Refresh();
    });

    public void Delete()
    {
        if (_service is not { SignedIn: true }) return;
        const string text = "Your devices stay paired. This cannot be undone.";
        if (_service.ByBrowser)
        {
            // Without a password only the page can ask who it is.
            Show(new AccountCard
            {
                Title = "Delete your account?", Text = text, Primary = "Continue in the browser", Secondary = "Cancel", OnSecondary = _ => Close(),
                OnPrimary = _ => _host?.OpenBrowser(_service.DeletePage) == true ? Close() : throw new AccountException("no_browser"),
            });
            return;
        }
        Show(new AccountCard
        {
            Title = "Delete your account?", Text = text, Field = "Password", Secret = true, Primary = "Delete account", Secondary = "Cancel", OnSecondary = _ => Close(),
            OnPrimary = async card =>
            {
                await _service.DeleteAsync(card.Value);
                Show(null);
            },
        });
    }

    // The box

    /// <summary>One at a time; what comes meanwhile runs after it. Offline, the next look or minute tries again.</summary>
    private async Task SyncAsync(bool write)
    {
        _writeDue |= write;
        if (_syncing || !SignedIn || !IsOn || _box is null) return;
        _syncing = true;
        var reached = false;
        try
        {
            var due = _writeDue || AccountBox.Is(_status, "write");
            _writeDue = false;
            _trouble = "";
            switch (await _box.CheckAsync(due, Recovery == "unsaved"))
            {
                case BoxState.Gone:
                    _boxGone = true;
                    break;
                case BoxState.OtherList:
                    OtherList();
                    break;
                case BoxState.WentBack:
                    // Once can be a restored backup. Again within a day is worth saying.
                    var last = _settings.Values.AccountWentBackAt;
                    _settings.Values.AccountWentBackAt = DateTimeOffset.UtcNow;
                    _settings.Save();
                    _wentBack = last is { } then && DateTimeOffset.UtcNow - then < TimeSpan.FromDays(1);
                    break;
                default:
                    _boxGone = false;
                    break;
            }
            reached = true;
        }
        catch (AccountException e)
        {
            _writeDue |= write;
            _trouble = e.Code is "newer" or "state" ? AccountText.Of(e.Code) : "";
        }
        finally { _syncing = false; }
        Refresh();
        // Something changed while this ran.
        if (reached && _writeDue) _ = SyncAsync(true);
    }

    private async Task RemakeBoxAsync()
    {
        Do("box.gone");
        _boxGone = false;
        await SyncAsync(true);
    }

    /// <summary>Once a minute from the app: keeps a waiting PC reachable, tries a write again, and asks status every hour.</summary>
    public void Tick()
    {
        if (!Enabled) return;
        if (_joining is { With: null } waiting)
        {
            AllowPairing();
            if (waiting.Via == "tailscale") Core(new JsonObject { ["op"] = "tailscale" });
        }
        if (_writeDue) _ = SyncAsync(true);
        // The core ends an old recovery key when status is asked, at least once a day.
        if (++_minutes % 60 != 0) return;
        Refresh();
        _ = SyncAsync(false);
    }

    // Events

    internal void Handle(BridgeyEvent e)
    {
        if (!Enabled) return;
        if (e.Kind != BridgeyEventKind.Account) return;
        JsonNode? d = null;
        try { d = string.IsNullOrEmpty(e.Text) ? null : JsonNode.Parse(e.Text); }
        catch (JsonException) { }
        var id = Read.Text(d?["deviceId"]) ?? e.DeviceId ?? "";
        var name = Read.Text(d?["name"]) ?? _owner.Devices.FirstOrDefault(x => x.Id == id)?.Name ?? "A device";
        switch (e.Name)
        {
            case "status":
                Refresh();
                break;
            case "look":
                _ = LookAsync();
                _ = SyncAsync(_writeDue);
                break;
            case "write":
                _ = SyncAsync(true);
                break;
            case "join_request" when _adding?.DeviceId != id:
                var adding = new Adding { DeviceId = id, Name = name };
                Question(adding);
                _host?.Notify($"Add {name} to your devices?");
                break;
            case "approved" when _queued is { } queued && queued.DeviceId == id:
                _queued = null;
                if (Read.Text(d?["error"]) is { } error) Problem(AccountText.Of(error), "Try again", () => ApproveAsync(queued));
                else Approved(queued, AccountBox.Is(d, "waiting"));
                break;
            case "declined" when _joining is { } asked:
                StopJoining();
                Refresh();
                Problem("Your other device said no.", "Ask again", () => Again(asked));
                break;
            case "declined":
                Tell($"{name} said no");
                break;
            case "not_checked" when _card?.Title == HasToConfirm(name):
                Tell(HasToConfirm(name), "This PC's Tailscale could not.");
                break;
            case "expired" when _joining is { } late:
                NobodyAnswered(late);
                break;
            case "tailscale":
                _onTailscale = d?["devices"] is JsonArray found ? [.. found.Where(f => !AccountBox.Is(f, "paired")).Select(Found).OfType<Place>()] : [];
                NearbyChanged();
                DevicesChanged();
                break;
            case "key_differs":
                if (!_differs.Contains(name)) _differs.Add(name);
                Refresh();
                break;
            case "invited":
                Invited(id, name);
                _host?.Notify($"{name} asks to add this PC to your devices");
                break;
            case "joined":
                Joined(AccountBox.Is(d, "waiting"));
                break;
            case "added":
                // Every device added elsewhere is said out loud, so one nobody expected is noticed.
                if (!AccountBox.Is(d, "here") && id != _client.DeviceId) _host?.Notify($"{name} was added to your devices");
                Refresh();
                break;
            case "removed":
                if (id == _client.DeviceId) _host?.Notify("This PC was removed from your devices");
                else _owner.AccountRemoved(id);
                Refresh();
                break;
            case "recovery_changed":
                Refresh();
                if (KeyNotice() is { } notice) _host?.Notify(notice.Text);
                break;
            case "conflict":
                if (Read.Text(d?["error"]) == "newer") _trouble = AccountText.Of("newer");
                else _conflict = true;
                Refresh();
                break;
            case "own" or "settings":
                Apps();
                break;
            case "reset":
                Refresh();
                _host?.Notify("Your list of devices was started again");
                break;
        }
    }

    /// <summary>A phone said yes on the Tailscale way; a listed computer still has to see this PC on its own Tailscale.</summary>
    private void WaitForCheck() => Show(new AccountCard
    {
        Title = "One of your computers has to confirm this PC",
        Busy = true,
        Secondary = "Cancel",
        OnSecondary = _ =>
        {
            Core(new JsonObject { ["op"] = "join.cancel" });
            Show(null);
            return Task.CompletedTask;
        },
    });

    private static Place? Found(JsonNode? f) => Read.Text(f?["host"]) is { } host && f!["port"] is JsonValue v && v.TryGetValue<ushort>(out var port)
        ? new Place(Read.Text(f["name"]) ?? host, Read.Text(f["platform"]), host, port) : null;

    private void Joined(bool waiting)
    {
        if (waiting)
        {
            _joining?.Cancel.Cancel();
            _joining = null;
            WaitForCheck();
            return;
        }
        var via = _joining;
        // Done: nothing left to cancel.
        _joining = null;
        via?.Cancel.Cancel();
        _takesApps |= _restoring;
        _restoring = false;
        try { _client.AllowPairing(TimeSpan.Zero); }
        catch (BridgeyException) { }
        Refresh();
        Show(null);
        _ = SyncAsync(false);
    }
}
