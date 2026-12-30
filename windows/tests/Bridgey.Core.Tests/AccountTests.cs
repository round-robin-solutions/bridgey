using System.Net;
using System.Text;
using System.Text.Json.Nodes;
using Bridgey.Accounts;
using Bridgey.ViewModels;
using Xunit;

namespace Bridgey.Tests;

/// <summary>The two services, answered by a script: what was asked, in order, with the body and headers.</summary>
internal sealed class FakeServices : HttpMessageHandler
{
    public readonly List<(string Call, string Body, HttpRequestMessage Request)> Asked = [];
    public Func<string, string, (int Status, string Body)> Answer = (_, _) => (200, "{}");

    protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancel)
    {
        var body = request.Content is null ? "" : await request.Content.ReadAsStringAsync(cancel);
        var call = $"{request.Method} {request.RequestUri!.AbsolutePath}";
        lock (Asked) Asked.Add((call, body, request));
        var (status, text) = Answer(call, body);
        return new HttpResponseMessage((HttpStatusCode)status) { Content = new StringContent(text) };
    }
}

internal sealed class FakeAccountHost : IAccountHost
{
    public UnlockAnswer Lock = UnlockAnswer.Unlocked;
    public readonly List<string> Asked = [];
    public readonly List<string> Notices = [];
    public Task<UnlockAnswer> UnlockAsync(string reason)
    {
        Asked.Add(reason);
        return Task.FromResult(Lock);
    }
    public void OpenLockSettings() { }
    public bool OpenBrowser(string url) => true;
    public Task<TailscaleState> TailscaleAsync() => Task.FromResult(TailscaleState.Ready);
    public void OpenTailscale() { }
    public void CopySecret(string text) { }
    public Task<string?> SaveAsync(string name, string kind) => Task.FromResult<string?>(null);
    public Task<bool> ConfirmAsync(string title, string text, string action) => Task.FromResult(true);
    public void Notify(string title, string? request = null) => Notices.Add(title);
    public void RemoveNotice() { }
    public void Show() { }
}

public sealed class AccountServiceTests
{
    private const string SignIn = "https://auth.example.test";
    private const string Box = "https://box.example.test";
    private readonly FakeServices _services = new();
    private readonly MemorySecretStore _store = new();

    private AccountService Service() => new(SignIn, Box, _store, _services);

    private static string Tokens(string access, string refresh) => $$"""{"access_token":"{{access}}","refresh_token":"{{refresh}}","expires_in":300}""";

    /// <summary>Signed out while a refresh was on its way: its answer is dropped, not saved.</summary>
    [Fact]
    public async Task TheAnswerToARefreshIsDroppedOnceSignedOut()
    {
        _store.Store("signin", Encoding.UTF8.GetBytes("""{"refresh":"refresh-0","email":"a@example.test"}"""));
        var service = Service();
        _services.Answer = (call, _) =>
        {
            if (!call.EndsWith("/oauth2/token", StringComparison.Ordinal)) return (200, "{}");
            service.SignOutAsync().GetAwaiter().GetResult();
            return (200, Tokens("access-1", "refresh-1"));
        };
        var refused = await Assert.ThrowsAsync<AccountException>(() => service.BoxAsync(null, TestContext.Current.CancellationToken));
        Assert.Equal("signed_out", refused.Code);
        Assert.False(service.SignedIn);
        Assert.Null(_store.Load("signin"));
    }

    [Fact]
    public async Task APasswordSignInBindsTheCodeToThisAppAndKeepsOnlyTheRefreshToken()
    {
        _services.Answer = (call, body) => call == "POST /native/v1/authorize"
            ? (200, new JsonObject { ["authorization_code"] = "c1", ["state"] = JsonNode.Parse(body)!["state"]!.GetValue<string>(), ["iss"] = SignIn + "/api/auth" }.ToJsonString())
            : (200, Tokens("access-1", "refresh-1"));
        var service = Service();
        await service.PasswordAsync("a@example.test", "long password", TestContext.Current.CancellationToken);

        var challenge = JsonNode.Parse(_services.Asked[0].Body)!["code_challenge"]!.GetValue<string>();
        var form = System.Web.HttpUtility.ParseQueryString(_services.Asked[1].Body);
        var hash = System.Security.Cryptography.SHA256.HashData(Encoding.ASCII.GetBytes(form["code_verifier"]!));
        Assert.Equal(challenge, System.Buffers.Text.Base64Url.EncodeToString(hash));
        Assert.Equal(AccountService.InAppRedirect, form["redirect_uri"]);
        Assert.Equal(Box, form["resource"]);
        var kept = Encoding.UTF8.GetString(_store.Load("signin")!);
        Assert.Contains("refresh-1", kept);
        Assert.DoesNotContain("access-1", kept);
        Assert.DoesNotContain("long password", kept);
    }

    [Fact]
    public async Task AnAnswerForAnotherRequestOrServiceIsRefused()
    {
        _services.Answer = (_, _) => (200, """{"authorization_code":"c1","state":"someone else's","iss":"https://auth.example.test/api/auth"}""");
        await Assert.ThrowsAsync<AccountException>(() => Service().PasswordAsync("a@example.test", "x", TestContext.Current.CancellationToken));
        Assert.Single(_services.Asked);
        Assert.False(Service().SignedIn);
    }

    [Fact]
    public async Task ARefusedAccessTokenIsRenewedOnceAndAnEndedSignInIsForgotten()
    {
        _store.Store("signin", """{"refresh":"r0","email":"a@example.test"}"""u8.ToArray());
        var refreshes = 0;
        _services.Answer = (call, _) => call switch
        {
            "POST /api/auth/oauth2/token" => (200, Tokens($"a{++refreshes}", $"r{refreshes}")),
            _ => refreshes < 2 ? (401, """{"error":"unauthorized"}""") : (404, """{"error":"no_box"}"""),
        };
        var service = Service();
        var (box, same) = await service.BoxAsync(null, TestContext.Current.CancellationToken);
        Assert.True(box is null && !same);
        Assert.Equal(2, refreshes);
        Assert.Contains("r2", Encoding.UTF8.GetString(_store.Load("signin")!));

        _services.Answer = (call, _) => call.EndsWith("token") ? (400, """{"error":"invalid_grant"}""") : (401, "{}");
        var e = await Assert.ThrowsAsync<AccountException>(() => service.BoxAsync(null, TestContext.Current.CancellationToken));
        Assert.Equal("signed_out", e.Code);
        Assert.False(service.SignedIn);
        Assert.Null(_store.Load("signin"));
    }

    [Theory]
    [InlineData("code=c&state=s&iss=i", "c", null)]
    [InlineData("code=c&state=x&iss=i", null, "browser")]
    [InlineData("code=c&state=s", null, "browser")]
    [InlineData("code=c&state=s&state=s&iss=i", null, "browser")]
    [InlineData("error=access_denied&state=s&iss=i", null, "browser_cancelled")]
    public void TheBrowsersAnswerMustBeOurs(string query, string? code, string? error)
    {
        if (error is null) Assert.Equal(code, Loopback.Code(query, "s", "i"));
        else Assert.Equal(error, Assert.Throws<AccountException>(() => Loopback.Code(query, "s", "i")).Code);
    }

    [Theory]
    [InlineData("""{"BackendState":"Running"}""", "", TailscaleState.Ready)]
    [InlineData("""{"BackendState":"NeedsLogin"}""", "", TailscaleState.SignedOut)]
    [InlineData("""{"BackendState":"NeedsMachineAuth"}""", "", TailscaleState.NotApproved)]
    [InlineData("""{"BackendState":"InUseOtherUser"}""", "", TailscaleState.NoRights)]
    [InlineData("""{"BackendState":"Stopped"}""", "", TailscaleState.Stopped)]
    [InlineData("", "Access denied: status access denied", TailscaleState.NoRights)]
    [InlineData("", "failed to connect to local tailscaled", TailscaleState.Stopped)]
    public void TailscaleSaysWhatIsMissing(string output, string errors, TailscaleState expected) => Assert.Equal(expected, Tailscale.Read(output, errors));
}

/// <summary>The Account page: nothing is signed without the lock, and the key and the box keep their order.</summary>
public sealed class AccountViewModelTests
{
    private const string Phone = "11111111-1111-4111-8111-111111111111";
    private const string Key = "7K2M-Q9XR-4TBV-H3WN-8PDC-J5FY-6ZGA";
    private readonly FakeClient _client = new();
    private readonly FakeServices _services = new();
    private readonly FakeAccountHost _host = new();
    private readonly MemorySecretStore _store = new();

    private MainViewModel Open(string state, string url = "", bool enabled = true)
    {
        _client.PhoneAnswers["status"] = $$$"""{"ok":true,"status":{"state":"{{{state}}}","via":["tailscale"],"recovery":"none"},"trust":{"members":[],"waiting":[],"removed":[]}}""";
        var model = new MainViewModel(_client, new SettingsViewModel(new AppSettings(), _ => { }, "Test PC"), new InlineDispatcher(), new FakeClipboard(), new FakeAlerts(), new FakeFiles(),
            accounts: new AccountService(url, url, _store, _services), accountHost: _host, accountsEnabled: enabled);
        model.Account.Start();
        return model;
    }

    private IEnumerable<string> Ops(string op) => _client.PhoneCommands.Where(c => c.Area == PhoneArea.Account && c.Command.Contains($"\"op\":\"{op}\"")).Select(c => c.Command);

    /// <summary>bridgey_core found a new device on Tailscale: a code nobody here asked for, with Allow pairing off.</summary>
    private void Code() => _client.Emit(new BridgeyEvent(BridgeyEventKind.PairingCode, 0, 9, Phone, "Pixel 9", "482913", null));

    private void Finished()
    {
        _client.State.Devices.Add(new SnapshotDevice { DeviceId = Phone, Name = "Pixel 9", Platform = "android", Connected = true });
        _client.Emit(new BridgeyEvent(BridgeyEventKind.PairingFinished, 0, 9, Phone, "Pixel 9", "", null));
    }

    /// <summary>ACCOUNTS_ENABLED=0: the core is not asked anything, a code is an ordinary pairing, and nothing is stored.</summary>
    [Fact]
    public void WithoutTheSwitchNothingRuns()
    {
        var model = Open("on", enabled: false);
        model.Account.Opened();
        model.Account.Tick();
        _client.Emit(new BridgeyEvent(BridgeyEventKind.Account, 0, 0, Phone, "request", """{"request":"r1"}""", null));
        model.Account.AnswerFromNotice("r1", true);
        Assert.DoesNotContain(_client.PhoneCommands, c => c.Area == PhoneArea.Account);
        Assert.False(model.Account.HandlePairing(new BridgeyEvent(BridgeyEventKind.PairingCode, 0, 9, Phone, "Pixel 9", "482913", null)));
        Assert.Null(_store.Load("signin"));
        Assert.Equal(Edition.AccountsEnabled, SettingsViewModel.Sections.Any(s => s.Key == "account"));
        model.Dispose();
    }

    [Fact]
    public void WithoutServicesOnlyTailscaleIsOffered()
    {
        var account = Open("off").Account;
        Assert.True(account.ShowsTurnOn && account.ShowsTailscale);
        Assert.False(account.ShowsBrowser || account.ShowsEmail || account.CanCreate);
    }

    [Fact]
    public void ANewDeviceIsApprovedOnlyAfterTheCodeAndTheLock()
    {
        var model = Open("on");
        _client.PhoneAnswers["approve"] = """{"ok":true,"queued":true}""";
        Code();
        Assert.Equal("482 913", model.Account.Card.Code);
        Assert.False(model.Pairing.IsCode);
        model.Account.Card.Scope = 1;
        model.Account.Primary();
        Assert.Contains("confirm 9 True", _client.Calls);
        Assert.Empty(Ops("approve"));
        Finished();
        Assert.Single(_host.Asked);
        var approve = JsonNode.Parse(Assert.Single(Ops("approve")))!;
        Assert.Equal("device", approve["scope"]!.GetValue<string>());
        Assert.True(approve["unlocked"]!.GetValue<bool>());
        // It had not asked to join yet: only bridgey_core's word that it did makes it one of the devices.
        Assert.True(model.Account.Card.Busy);
        _client.Emit(new BridgeyEvent(BridgeyEventKind.Account, 0, 0, Phone, "approved", $$"""{"deviceId":"{{Phone}}","scope":"device","waiting":false}""", null));
        Assert.False(model.Account.Card.Busy);
        Assert.Contains(Phone, model.Settings.Values.AccountOnlyHere);
    }

    [Fact]
    public void ARefusedLockSignsNothingAndKeepsTheQuestion()
    {
        var model = Open("on");
        _host.Lock = UnlockAnswer.Cancelled;
        Code();
        model.Account.Primary();
        Finished();
        Assert.Empty(Ops("approve"));
        Assert.True(model.Account.Card.AsksScope);
        Assert.False(model.Account.Card.HasCode);
        model.Account.Secondary();
        Assert.Single(Ops("decline"));
        Assert.DoesNotContain($"forget {Phone}", _client.Calls);
    }

    [Fact]
    public void ACodeThePersonAskedForStaysOnThePairingPage()
    {
        var model = Open("on");
        _client.State.AllowPairingSeconds = 100;
        Code();
        Assert.True(model.Pairing.IsCode);
        Assert.False(model.Account.ShowsCard);
    }

    [Fact]
    public async Task TheFirstBoxWaitsUntilTheRecoveryKeyIsSaved()
    {
        var puts = 0;
        _store.Store("signin", """{"refresh":"r0","email":"a@example.test"}"""u8.ToArray());
        _services.Answer = (call, _) => call switch
        {
            "POST /api/auth/oauth2/token" => (200, """{"access_token":"a","refresh_token":"r","expires_in":300}"""),
            "PUT /v1/box" => (200, $$"""{"revision":"v{{++puts}}"}"""),
            _ => (404, """{"error":"no_box"}"""),
        };
        _client.PhoneAnswers["start"] = $$"""{"ok":true,"recoveryKey":"{{Key}}"}""";
        _client.PhoneAnswers["box.write"] = """{"ok":true,"write":{"body":"{\"previous\":null}","writer":"w","signature":"s"}}""";
        var account = Open("off", "https://example.test").Account;
        account.ContinueSignedIn();
        await Until(() => account.Card.HasKey);
        Assert.Equal(7, account.Card.Key.Count);
        account.Card.Value = "zzzz";
        account.Primary();
        Assert.True(account.Card.HasError);
        Assert.Empty(Ops("recovery.saved"));

        _client.PhoneAnswers["status"] = """{"ok":true,"status":{"state":"on","via":["account"],"recovery":"set"},"trust":{"members":[]}}""";
        account.Card.Value = "6z ga";
        account.Primary();
        Assert.Single(Ops("recovery.saved"));
        await Until(() => puts == 1);
        Assert.Equal("s", _services.Asked.Last(a => a.Call == "PUT /v1/box").Request.Headers.GetValues("Bridgey-Signature").Single());
        Assert.False(account.Card.HasKey);
    }

    [Fact]
    public async Task ABoxThatDisappearedIsNeverMadeAgainByItself()
    {
        _store.Store("signin", """{"refresh":"r0","email":"a@example.test"}"""u8.ToArray());
        _services.Answer = (call, _) => call.EndsWith("token") ? (200, """{"access_token":"a","refresh_token":"r","expires_in":300}""") : (404, """{"error":"no_box"}""");
        _client.PhoneAnswers["box.write"] = """{"ok":true,"write":{"body":"{\"previous\":\"v1\"}","writer":"w","signature":"s"}}""";
        var account = Open("on", "https://example.test").Account;
        _client.Emit(new BridgeyEvent(BridgeyEventKind.Account, 0, 0, null, "write", "{}", null));
        await Until(() => account.Notices.Any(n => n.HasButton));
        Assert.DoesNotContain(_services.Asked, a => a.Call == "PUT /v1/box");
        Assert.Empty(Ops("box.gone"));
    }

    /// <summary>Only the person's own permanent devices are offered the list.</summary>
    [Fact]
    public void ServersGuestsAndLinkOnlyDevicesAreNotOfferedTheList()
    {
        _client.State.Devices.AddRange([
            new SnapshotDevice { DeviceId = "mine", Name = "Mac", Platform = "macos" },
            new SnapshotDevice { DeviceId = "server", Name = "Server", Platform = "cli" },
            new SnapshotDevice { DeviceId = "link", Name = "Laptop", Platform = "windows", PairedBy = "invite", UsualFeatures = false },
            new SnapshotDevice { DeviceId = "guest", Name = "Friend", Platform = "android", Guest = new SnapshotGuest { SecondsLeft = 60, Own = true } },
        ]);
        var model = Open("on");
        model.Refresh();
        Assert.Equal(["mine"], model.Account.Devices.Where(d => d.AddText.Length > 0).Select(d => d.Id));
    }

    /// <summary>A PC set up again waits for the others' data, then takes the muted apps of the newest other PC.</summary>
    [Fact]
    public void ARestoredPcGetsItsAppChoicesBack()
    {
        var model = Open("off");
        model.Account.Restore();
        var me = _client.DeviceId;
        _client.PhoneAnswers["status"] = $$$"""{"ok":true,"status":{"state":"on","via":["account"],"recovery":"set"},"trust":{"members":[{"deviceId":"{{{me}}}","name":"PC","platform":"windows","self":true},{"deviceId":"old","name":"Old PC","platform":"windows","addedAt":5}]}}""";
        _client.PhoneAnswers["data"] = """{"ok":true,"settings":{},"own":{},"pending":true}""";
        _client.Emit(new BridgeyEvent(BridgeyEventKind.Account, 0, 0, null, "joined", """{"scope":"all","waiting":false}""", null));
        Assert.Empty(model.Settings.Values.MutedApps);
        Assert.Empty(Ops("own.put"));
        _client.PhoneAnswers["data"] = """{"ok":true,"settings":{},"own":{"old":{"apps":{"org.example.chat":false,"org.example.mail":true}}}}""";
        _client.Emit(new BridgeyEvent(BridgeyEventKind.Account, 0, 0, null, "own", """{"deviceId":"old"}""", null));
        Assert.Equal(["org.example.chat"], model.Settings.Values.MutedApps);
        Assert.False(model.Notifications.Apps.Single().IsShown);
        Assert.Contains("org.example.chat", Ops("own.put").Last());
    }

    [Fact]
    public async Task SigningOutKeepsThisPcOnTheList()
    {
        _store.Store("signin", """{"refresh":"r0","email":"a@example.test"}"""u8.ToArray());
        var account = Open("on", "https://example.test").Account;
        await Until(() => account.Ready);
        account.SignOut();
        await Until(() => !account.SignedIn && account.Ready);
        Assert.Empty(Ops("leave"));
        Assert.True(account.ShowsManage);
        Assert.DoesNotContain(account.Notices, n => n.Button == "Sign in");
        account.Leave();
        Assert.Single(Ops("leave"));
    }

    [Fact]
    public void ARemovedDeviceLeavesNoAllowanceBehind()
    {
        var model = Open("on");
        model.Settings.SetCallsAllowed(Phone, true);
        _client.Emit(new BridgeyEvent(BridgeyEventKind.Account, 0, 0, Phone, "removed", $$"""{"deviceId":"{{Phone}}","name":"Pixel 9","here":false}""", null));
        Assert.False(model.Settings.IsCallsAllowed(Phone));
    }

    private static async Task Until(Func<bool> done)
    {
        for (var i = 0; i < 200 && !done(); i++) await Task.Delay(25);
        Assert.True(done());
    }
}
