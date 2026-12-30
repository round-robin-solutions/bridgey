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

    /// <summary>Asked to sign in again, and somebody else did: the PC keeps the account it has. The same person's new sign-in ends the old.</summary>
    [Theory]
    [InlineData("p1", "refresh-1", "refresh-0")]
    [InlineData("p2", "refresh-0", "refresh-1")]
    public async Task SigningInAgainStaysWithTheSamePerson(string person, string kept, string ended)
    {
        _store.Store("signin", Encoding.UTF8.GetBytes("""{"refresh":"refresh-0","email":"a@example.test","person":"p1"}"""));
        var claims = System.Buffers.Text.Base64Url.EncodeToString(Encoding.UTF8.GetBytes($$"""{"sub":"{{person}}","email":"a@example.test"}"""));
        _services.Answer = (call, body) => call switch
        {
            "POST /native/v1/authorize" => (200, new JsonObject { ["authorization_code"] = "c1", ["state"] = JsonNode.Parse(body)!["state"]!.GetValue<string>(), ["iss"] = SignIn + "/api/auth" }.ToJsonString()),
            "POST /api/auth/oauth2/token" => (200, $$"""{"access_token":"access-1","refresh_token":"refresh-1","id_token":"h.{{claims}}.s","expires_in":300}"""),
            _ => (200, "{}"),
        };
        var again = Service().PasswordAsync("a@example.test", "x", TestContext.Current.CancellationToken);
        if (person == "p1") await again;
        else Assert.Equal("other_person", (await Assert.ThrowsAsync<AccountException>(() => again)).Code);
        Assert.Contains(kept, Encoding.UTF8.GetString(_store.Load("signin")!));
        Assert.Contains(ended, Assert.Single(_services.Asked, a => a.Call.EndsWith("/revoke", StringComparison.Ordinal)).Body);
    }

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
    }

    /// <summary>bridgey_core says who is approved for this PC only.</summary>
    [Fact]
    public void ADeviceForThisPcOnlyIsOfferedToAll()
    {
        _client.State.Devices.Add(new SnapshotDevice { DeviceId = Phone, Name = "Pixel 9", Platform = "android", AccountScope = "device" });
        Assert.Equal("Trust on all my devices", Assert.Single(Open("on").Account.Devices).AddText);
    }

    private const string Listed = """{"deviceId":"11111111-1111-4111-8111-111111111111","name":"Pixel 9","platform":"android","addedAt":5}""";

    private void Status(string recovery = "set", string more = "") => _client.PhoneAnswers["status"] =
        $$$"""{"ok":true,"status":{"state":"on","via":["account"],"recovery":"{{{recovery}}}"{{{more}}} },"trust":{"members":[{"deviceId":"{{{_client.DeviceId}}}","name":"PC","platform":"windows","self":true},{{{Listed}}}]} }""";

    private AccountViewModel OpenSignedIn(Func<string, string, (int, string)> answer)
    {
        _store.Store("signin", """{"refresh":"r0","email":"a@example.test"}"""u8.ToArray());
        _services.Answer = (call, body) => call == "POST /api/auth/oauth2/token" ? (200, """{"access_token":"a","refresh_token":"r","expires_in":300}""") : answer(call, body);
        _client.PhoneAnswers["box.call"] = """{"ok":true,"writer":"w","signature":"s"}""";
        var account = Open("on", "https://example.test").Account;
        Status();
        Event("status", "{}");
        return account;
    }

    private void Event(string name, string text, string? device = null) => _client.Emit(new BridgeyEvent(BridgeyEventKind.Account, 0, 0, device, name, text, null));

    /// <summary>What the device brought is asked about first; only the answer removes anything.</summary>
    [Fact]
    public void RemoveAsksAboutWhatTheDeviceBrought()
    {
        var model = Open("on");
        Status();
        Event("status", "{}");
        _client.PhoneAnswers["remove"] = """{"ok":false,"error":"brought","devices":[{"deviceId":"tab","name":"Tablet","platform":"android"},{"deviceId":"mac","name":"Mac","platform":"macos"},{"deviceId":"me","name":"PC","platform":"windows","needed":true}]}""";
        model.Account.Devices.Single(d => d.Id == Phone).Remove();
        Assert.Equal(["Tablet", "Mac"], model.Account.Card.Choices.Select(c => c.Name));
        Assert.All(model.Account.Card.Choices, c => Assert.True(c.Chosen));
        Assert.DoesNotContain("keep", Assert.Single(Ops("remove")));
        model.Account.Card.Choices[1].Toggle();
        _client.PhoneAnswers["remove"] = """{"ok":true}""";
        model.Account.Primary();
        Assert.Equal(["mac"], JsonNode.Parse(Ops("remove").Last())!["keep"]!.AsArray().Select(k => k!.GetValue<string>()));
        // One Remove asks for the lock once.
        Assert.Single(_host.Asked);
    }

    /// <summary>The box is written before the other sign-ins are ended, and those only when the person says so.</summary>
    [Fact]
    public async Task AfterRemoveTheBoxIsWrittenAndSigningOutTheOthersIsOffered()
    {
        var account = OpenSignedIn((call, _) => call == "PUT /v1/box" ? (200, """{"revision":"v2"}""") : (404, """{"error":"no_box"}"""));
        _client.PhoneAnswers["box.write"] = """{"ok":true,"write":{"body":"{}","writer":"w","signature":"s"}}""";
        account.Devices.Single(d => d.Id == Phone).Remove();
        await Until(() => account.Card.Title == "Sign out your other devices?");
        Assert.Contains(_services.Asked, a => a.Call == "PUT /v1/box");
        Assert.DoesNotContain(_services.Asked, a => a.Call == "POST /native/v1/sign-out");
        _services.Answer = (_, _) => (403, """{"code":"SIGN_IN_AGAIN"}""");
        account.Primary();
        await Until(() => account.Card.Title == "Sign in again");
        Assert.True(JsonNode.Parse(_services.Asked.Last(a => a.Call == "POST /native/v1/sign-out").Body)!["keep_this"]!.GetValue<bool>());
    }

    /// <summary>Closed before the key was saved: nothing else on the page comes first, and there is no way past it.</summary>
    [Fact]
    public void AnUnsavedKeyComesBeforeEverythingElse()
    {
        var model = Open("on");
        Status("unsaved");
        Event("invited", $$"""{"deviceId":"{{Phone}}","name":"Pixel 9"}""", Phone);
        Event("status", "{}");
        Assert.Equal("Save your recovery key", model.Account.Card.Title);
        Assert.Equal("Save your recovery key", model.Account.HomeText);
        Assert.False(model.Account.ShowsManage);
        _client.PhoneAnswers["recovery.show"] = $$"""{"ok":true,"recoveryKey":"{{Key}}"}""";
        model.Account.Primary();
        Assert.True(model.Account.Card.HasKey);
        Assert.False(model.Account.Card.HasSecondary || model.Account.Card.HasLink);
        Assert.Single(_host.Asked);
        Event("joined", """{"scope":"all","again":true}""");
        Assert.True(model.Account.Card.HasKey);
        Status();
        model.Account.Card.Value = "6zga";
        model.Account.Primary();
        Assert.Equal("Pixel 9 asks to add this PC to your devices", model.Account.Card.Title);
    }

    [Fact]
    public void ANewKeyNeedsThePresentOne()
    {
        var model = Open("on");
        Status();
        Event("status", "{}");
        _client.PhoneAnswers["recovery.check"] = """{"ok":true}""";
        _client.PhoneAnswers["recovery.new"] = $$"""{"ok":true,"recoveryKey":"{{Key}}"}""";
        model.Account.NewKey();
        model.Account.Card.Value = " old key ";
        model.Account.Primary();
        Assert.Equal("old key", JsonNode.Parse(Assert.Single(Ops("recovery.new")))!["oldKey"]!.GetValue<string>());
        Assert.True(model.Account.Card.HasKey);
    }

    /// <summary>Without the present key the list starts again. The old box's deletion is signed first and sent last.</summary>
    [Fact]
    public async Task StartingAgainKeepsTheOldBoxUntilTheNewKeyIsSaved()
    {
        var account = OpenSignedIn((call, _) => call == "GET /v1/box" ? (200, """{"box":"b","revision":"v7","writers":[],"recoveryWriter":null}""") : (200, "{}"));
        _client.PhoneAnswers["recovery.new"] = $$"""{"ok":true,"recoveryKey":"{{Key}}"}""";
        account.NewKey();
        account.Link();
        await Until(() => account.Ready);
        Assert.Empty(Ops("recovery.new"));
        account.Primary();
        await Until(() => account.Card.HasKey);
        var ops = _client.PhoneCommands.Where(c => c.Area == PhoneArea.Account).Select(c => c.Command).ToList();
        Assert.True(ops.FindIndex(c => c.Contains("\"box.call\"") && c.Contains("DELETE") && c.Contains("v7")) < ops.FindIndex(c => c.Contains("\"recovery.new\"")));
        Assert.DoesNotContain("oldKey", Assert.Single(Ops("recovery.new")));
        Assert.DoesNotContain(_services.Asked, a => a.Call == "DELETE /v1/account");
        account.Card.Value = "6zga";
        account.Primary();
        await Until(() => _services.Asked.Any(a => a.Call == "DELETE /v1/account"));
        Assert.Equal("s", _services.Asked.Last(a => a.Call == "DELETE /v1/account").Request.Headers.GetValues("Bridgey-Signature").Single());
    }

    /// <summary>A stolen device can ask this too: it names who asks, waits for a deliberate answer, and shows once.</summary>
    [Fact]
    public void AListStartedAgainIsJoinedOnlyOnPurpose()
    {
        var model = Open("on");
        Event("invited", $$"""{"deviceId":"{{Phone}}","name":"Study Mac","again":true}""", Phone);
        // It waits on the page, and opens only when the person opens it.
        Assert.False(model.Account.ShowsCard);
        var waits = Assert.Single(model.Account.Notices);
        Assert.Equal("Study Mac started your devices again. Join?", waits.Text);
        waits.Run();
        Assert.True(model.Account.Card.Careful);
        model.Account.Link();
        Assert.False(model.Account.ShowsCard);
        Assert.Empty(Ops("invite.answer"));
        Assert.Single(model.Account.Notices).Run();
        model.Account.Secondary();
        Assert.False(JsonNode.Parse(Assert.Single(Ops("invite.answer")))!["yes"]!.GetValue<bool>());
    }

    [Fact]
    public void ANewKeyMadeElsewhereIsSaidOnce()
    {
        var model = Open("on");
        Status();
        Event("restarted", $$"""{"by":"{{Phone}}"}""");
        const string says = "Pixel 9 made a new recovery key. The old one no longer works.";
        Assert.Equal(says, Assert.Single(_host.Notices));
        Assert.Single(model.Account.Notices, n => n.Text == says).Close();
        Event("status", "{}");
        Assert.Empty(model.Account.Notices);
    }

    [Fact]
    public void AFullListSaysWhatToDo()
    {
        var model = Open("on");
        Status(more: ",\"full\":true");
        Event("status", "{}");
        Assert.StartsWith("Your list is full.", Assert.Single(model.Account.Notices).Text);
    }

    /// <summary>A row for each entry, two with one ID too; nothing is ticked beforehand, and only the ticked go along.</summary>
    [Fact]
    public async Task StartingCleanHasATickForEachDevice()
    {
        var account = OpenSignedIn((call, _) => call switch
        {
            "GET /v1/box" => (200, """{"box":"b","revision":"v7","writers":[],"recoveryWriter":null}"""),
            "PUT /v1/box" => (200, """{"revision":"v8"}"""),
            _ => (200, "{}"),
        });
        Status(more: ",\"full\":true");
        Event("status", "{}");
        _client.PhoneAnswers["recovery.check"] = """{"ok":true}""";
        _client.PhoneAnswers["restore"] = $$$"""{"ok":true,"devices":[{"deviceId":"mac","name":"Mac","entry":"e1","same":true},{"deviceId":"mac","name":"Mac","entry":"e2","addedAt":1767400000000,"addedByName":"Phone","same":true}],"removed":[{"deviceId":"tab","name":"Tablet","entry":"e3"}],"doubles":[{"deviceId":"x","name":"PC","entry":"e4"}],"write":{"body":"{}","writer":"w","signature":"s"},"recoveryKey":"{{{Key}}}"}""";
        account.Notices.Single(n => n.HasButton).Run();
        await Until(() => account.Ready && account.Card.HasField);
        account.Card.Value = Key;
        account.Primary();
        await Until(() => account.Card.HasChoices);
        const string same = "Two devices claim to be this one. Tick only the one you know.";
        Assert.Equal([same, $"Added by Phone, {AccountText.Date(1767400000000)}\n{same}", "Removed", "Not trusted"], account.Card.Choices.Select(c => c.Detail));
        Assert.DoesNotContain(account.Card.Choices, c => c.Chosen);
        Assert.False(account.Card.Choices[3].CanChoose);
        account.Card.Choices[0].Toggle();
        account.Card.Choices[1].Toggle();
        account.Primary();
        Assert.True(account.Card.HasError);
        Assert.DoesNotContain(Ops("restore"), c => c.Contains("accept"));
        account.Card.Choices[1].Toggle();
        account.Card.Choices[2].Toggle();
        account.Primary();
        await Until(() => account.Card.HasKey);
        Assert.Equal(["e1", "e3"], JsonNode.Parse(Ops("restore").Last())!["keep"]!.AsArray().Select(k => k!.GetValue<string>()));
        Assert.Empty(Ops("restore.cancel"));
    }

    /// <summary>A deleted box is found and asked about, and goes back only on a yes.</summary>
    [Fact]
    public async Task ADeletedBoxIsPutBackOnlyOnAYes()
    {
        var account = OpenSignedIn((call, _) => call == "GET /v1/box/deleted" ? (200, """{"boxes":[{"box":"b","revision":"v7"}]}""") : (404, """{"error":"no_box"}"""));
        _client.PhoneAnswers["box.deleted"] = """{"ok":true,"found":{"revision":"v7","deletedAt":1767400000000,"devices":["PC","Mac"],"call":{"method":"POST","path":"/v1/box/deleted/v7","body":"{}","writer":"w","signature":"s"}}}""";
        Event("box_lost", """{"why":"writers"}""");
        Event("invited", $$"""{"deviceId":"{{Phone}}","name":"Study Mac","again":true}""", Phone);
        // Neither question hides the other, and neither opens by itself.
        await Until(() => account.Notices.Count(n => n.Button == "Answer") == 2);
        Assert.False(account.ShowsCard);
        account.Notices.Single(n => n.Text.EndsWith("Put it back?", StringComparison.Ordinal)).Run();
        Assert.Equal(["PC", "Mac"], account.Card.Lines);
        Assert.DoesNotContain(_services.Asked, a => a.Call.StartsWith("POST /v1/box", StringComparison.Ordinal));
        account.Secondary();
        Assert.Contains(Ops("box.deleted"), c => c.Contains("\"no\":\"v7\""));

        Event("box_lost", """{"why":"writers"}""");
        await Until(() => account.Ready && account.Notices.Any(n => n.Text.EndsWith("Put it back?", StringComparison.Ordinal)));
        account.Notices.Single(n => n.Text.EndsWith("Put it back?", StringComparison.Ordinal)).Run();
        account.Primary();
        await Until(() => _services.Asked.Any(a => a.Call == "POST /v1/box/deleted/v7"));
    }

    /// <summary>Bridgey was closed before the earlier list's box was replaced: it is offered, and goes only on a yes.</summary>
    [Fact]
    public async Task TheEarlierListsBoxIsReplacedOnlyOnAYes()
    {
        var account = OpenSignedIn((call, _) => call == "GET /v1/box" ? (200, """{"box":"b","revision":"v7","writers":[],"recoveryWriter":null}""") : (403, """{"error":"not_a_writer"}"""));
        _client.PhoneAnswers["box.read"] = """{"ok":true,"earlier":true,"call":{"method":"DELETE","path":"/v1/account","body":"{}","writer":"w","signature":"s"}}""";
        Event("write", "{}");
        await Until(() => account.Notices.Any(n => n.Button == "Replace it"));
        Assert.DoesNotContain(_services.Asked, a => a.Call.StartsWith("DELETE", StringComparison.Ordinal) || a.Call.StartsWith("PUT", StringComparison.Ordinal));
        account.Notices.Single(n => n.Button == "Replace it").Run();
        await Until(() => account.Card.Title == "Sign in again");
        Assert.Single(_services.Asked, a => a.Call == "DELETE /v1/account");
    }

    /// <summary>A second device with a listed one's ID is shown and never trusted. It goes by its entry, and its adder can go too.</summary>
    [Fact]
    public void ASecondDeviceWithOneIdIsShownAndRemovedByItsEntry()
    {
        var model = Open("on");
        _client.PhoneAnswers["status"] = $$$"""{"ok":true,"status":{"state":"on","via":["account"],"recovery":"set"},"trust":{"members":[{{{Listed}}}],"doubles":[{"entry":"e9","deviceId":"mac","name":"Study Mac","platform":"macos","addedBy":"{{{Phone}}}","addedByName":"Pixel 9"}]}}""";
        Event("same_id", """{"deviceId":"mac","name":"Study Mac","entry":"e9","byName":"Pixel 9"}""");
        Assert.Equal("A second Study Mac, added by Pixel 9. Not trusted.", Assert.Single(_host.Notices));
        var second = model.Account.Devices.Single(d => d.Id == "e9");
        Assert.Equal(("A second Study Mac", "Added by Pixel 9. Not trusted.", "Remove Pixel 9"), (second.Name, second.Detail, second.AddText));
        second.Remove();
        var remove = JsonNode.Parse(Assert.Single(Ops("remove")))!;
        Assert.Equal("e9", remove["entry"]!.GetValue<string>());
        Assert.Null(remove["deviceId"]);
        second.Add();
        Assert.Equal(Phone, JsonNode.Parse(Ops("remove").Last())!["deviceId"]!.GetValue<string>());
    }

    /// <summary>What a device added stays when it leaves, unless the person removes it.</summary>
    [Fact]
    public void ADeviceThatLeftAsksAboutWhatItAdded()
    {
        var model = Open("on");
        Status();
        Event("removed", $$"""{"deviceId":"tab","name":"Tablet","left":true,"brought":[{"deviceId":"{{Phone}}","name":"Pixel 9"}]}""", "tab");
        Assert.Equal("Tablet left your devices. It had added Pixel 9.", model.Account.Card.Title);
        model.Account.Primary();
        Assert.Empty(Ops("remove"));
        Assert.True(model.Account.ShowsManage);
        Event("removed", $$"""{"deviceId":"tab","name":"Tablet","left":true,"brought":[{"deviceId":"{{Phone}}","name":"Pixel 9"}]}""", "tab");
        model.Account.Secondary();
        Assert.Single(Ops("remove"));
    }

    /// <summary>The switches set by hand go along; the screen's never do.</summary>
    [Fact]
    public void SwitchesSetByHandAreSharedWithoutTheScreen()
    {
        _client.State.Defaults = new() { ["clipboard"] = true, ["files"] = true, ["screen_draft1"] = false };
        _client.State.Devices.Add(new SnapshotDevice { DeviceId = Phone, Name = "Pixel 9", Platform = "android", Local = new() { ["clipboard"] = false, ["files"] = true, ["screen_draft1"] = true } });
        _client.PhoneAnswers["data"] = """{"ok":true,"settings":{},"own":{}}""";
        Open("on");
        Status();
        Event("status", "{}");
        var switches = JsonNode.Parse(Ops("own.put").Last())!["data"]!["switches"]!;
        Assert.Equal($$$"""{"{{{Phone}}}":{"clipboard":false}}""", switches.ToJsonString());
    }

    /// <summary>A file that waits to go on shows even when its event was missed.</summary>
    [Fact]
    public void AWaitingFileShowsWithoutItsEvent()
    {
        var model = Open("on");
        _client.State.Waiting.Add(new SnapshotWaiting { Transfer = 4, DeviceId = Phone, Name = "film.mp4", Size = 900 });
        model.Refresh();
        Assert.Equal("Waiting to continue", Assert.Single(model.Activity, a => a.Request == 4).Status);
        model.Refresh();
        Assert.Single(model.Activity, a => a.Request == 4);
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
        _services.Answer = (call, _) => call.EndsWith("token") ? (200, """{"access_token":"a","refresh_token":"r","expires_in":300}""")
            : call.EndsWith("deleted") ? (200, """{"boxes":[]}""") : (404, """{"error":"no_box"}""");
        _client.PhoneAnswers["box.write"] = """{"ok":true,"write":{"body":"{\"previous\":\"v1\"}","writer":"w","signature":"s"}}""";
        _client.PhoneAnswers["box.none"] = """{"ok":true,"lost":true}""";
        _client.PhoneAnswers["box.deleted"] = """{"ok":true,"found":null}""";
        var account = Open("on", "https://example.test").Account;
        _client.Emit(new BridgeyEvent(BridgeyEventKind.Account, 0, 0, null, "write", "{}", null));
        _client.Emit(new BridgeyEvent(BridgeyEventKind.Account, 0, 0, null, "box_lost", """{"why":"no_box"}""", null));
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
        _client.PhoneAnswers["data"] = """{"ok":true,"settings":{},"own":{"old":{"apps":{"org.example.chat":false,"org.example.mail":true},"switches":{"old":{"files":false,"screen_draft1":true}}}}}""";
        _client.Emit(new BridgeyEvent(BridgeyEventKind.Account, 0, 0, null, "own", """{"deviceId":"old"}""", null));
        Assert.Equal(["org.example.chat"], model.Settings.Values.MutedApps);
        Assert.False(model.Notifications.Apps.Single().IsShown);
        Assert.Contains("org.example.chat", Ops("own.put").Last());
        Assert.Contains("feature old files False", _client.Calls);
        Assert.DoesNotContain("feature old screen_draft1 True", _client.Calls);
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
